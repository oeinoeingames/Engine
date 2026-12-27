//! Repeatable random numbers without modulo bias.
//!
//! The same seed gives the same results on every platform, so replays stay valid.
//! This generator is for games. Do not use it for passwords, tokens or money.
use core::ops::{Bound, RangeBounds};

/// A small random stream (SplitMix64). Any seed is fine, including zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng(u64);

/// Integers accepted by [`Rng::range`].
pub trait Integer: Copy + sealed::Wide {}
mod sealed {
    pub trait Wide {
        const MIN: i128;
        const MAX: i128;
        fn wide(self) -> i128;
        fn narrow(value: i128) -> Self;
    }
}
macro_rules! integers {
    ($($t:ty)*) => {$(
        impl Integer for $t {}
        impl sealed::Wide for $t {
            const MIN: i128 = <$t>::MIN as i128;
            const MAX: i128 = <$t>::MAX as i128;
            fn wide(self) -> i128 {
                self as i128
            }
            fn narrow(value: i128) -> Self {
                value as $t
            }
        }
    )*};
}
integers!(u8 u16 u32 u64 usize i8 i16 i32 i64 isize);

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The position in the stream. `Rng::new(rng.state())` continues from here,
    /// so a save file needs only this number.
    pub const fn state(&self) -> u64 {
        self.0
    }

    /// Split off a separate stream. Use one for visual effects so that drawing
    /// never changes the numbers the game rules receive.
    pub fn fork(&mut self) -> Self {
        Self(self.next_u64())
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// A number from 0 up to but not including `count`, each equally likely.
    ///
    /// `next_u64() % count` favors small results whenever `count` does not divide
    /// 2^64. This discards the few surplus values and draws again (Lemire's method).
    ///
    /// # Panics
    /// Panics if `count` is zero.
    #[track_caller]
    pub fn below(&mut self, count: u64) -> u64 {
        assert!(count > 0, "cannot choose from an empty range");
        let mut product = u128::from(self.next_u64()) * u128::from(count);
        if (product as u64) < count {
            // 2^64 mod count: the number of surplus values.
            let surplus = count.wrapping_neg() % count;
            while (product as u64) < surplus {
                product = u128::from(self.next_u64()) * u128::from(count);
            }
        }
        (product >> 64) as u64
    }

    /// An integer from a range such as `1..=6` or `0..len`, each equally likely.
    ///
    /// # Panics
    /// Panics if the range is empty.
    #[track_caller]
    pub fn range<T: Integer>(&mut self, range: impl RangeBounds<T>) -> T {
        let first = match range.start_bound() {
            Bound::Included(v) => v.wide(),
            Bound::Excluded(v) => v.wide() + 1,
            Bound::Unbounded => T::MIN,
        };
        let last = match range.end_bound() {
            Bound::Included(v) => v.wide(),
            Bound::Excluded(v) => v.wide() - 1,
            Bound::Unbounded => T::MAX,
        };
        assert!(first <= last, "cannot choose from an empty range");
        // Only a full 64-bit range has 2^64 values, and it needs no reduction.
        let offset = match u64::try_from(last - first + 1) {
            Ok(count) => self.below(count),
            Err(_) => self.next_u64(),
        };
        T::narrow(first + i128::from(offset))
    }

    /// A fraction from 0.0 up to but not including 1.0.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 * (1.0 / 16_777_216.0)
    }

    /// A number from `low` up to but not including `high`.
    ///
    /// # Panics
    /// Panics unless `low < high` and their difference is finite.
    #[track_caller]
    pub fn range_f32(&mut self, low: f32, high: f32) -> f32 {
        assert!(
            low < high && (high - low).is_finite(),
            "invalid range of numbers"
        );
        let value = low + (high - low) * self.unit();
        // Rounding can reach the excluded end.
        if value < high {
            value
        } else {
            high.next_down()
        }
    }

    /// True with this probability. 0.0 is never and 1.0 is always.
    pub fn chance(&mut self, probability: f32) -> bool {
        self.unit() < probability
    }

    /// One element, each equally likely, or `None` from an empty slice.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get(self.range(0..items.len()))
    }

    /// An index chosen in proportion to its weight, such as a loot table.
    /// `None` if every weight is zero.
    pub fn weighted(&mut self, weights: &[u32]) -> Option<usize> {
        let total: u64 = weights.iter().copied().map(u64::from).sum();
        if total == 0 {
            return None;
        }
        let mut ticket = self.below(total);
        weights.iter().position(|&weight| {
            let weight = u64::from(weight);
            let chosen = ticket < weight;
            if !chosen {
                ticket -= weight;
            }
            chosen
        })
    }

    /// Reorder the slice, each order equally likely.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.range(0..=last));
        }
    }
}

/// A different seed for each live game. Pass it to [`Rng::new`] once at the start.
/// Replays must keep the seed they recorded. Unlike `std::process::id`, this also
/// works in a browser and on Switch.
#[cfg(any(
    feature = "std",
    target_os = "none",
    all(feature = "host", target_family = "wasm")
))]
pub fn seed() -> u64 {
    #[cfg(all(feature = "host", target_family = "wasm"))]
    {
        crate::web::random_seed()
    }
    #[cfg(all(not(feature = "std"), target_os = "none"))]
    {
        // The console's clock. Mixing separates launches that are close together.
        Rng::new(crate::diagnostics::ticks()).next_u64()
    }
    #[cfg(all(feature = "std", not(all(feature = "host", target_family = "wasm"))))]
    {
        use std::hash::{BuildHasher, Hasher};
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_published_splitmix64_sequence() {
        let mut rng = Rng::new(1234567);
        assert_eq!(rng.next_u64(), 6457827717110365317);
        assert_eq!(rng.next_u64(), 3203168211198807973);
        let mut resumed = Rng::new(rng.state());
        assert_eq!(rng.next_u64(), resumed.next_u64());
    }

    #[test]
    fn large_ranges_have_no_modulo_bias() {
        // With %, two thirds of the results would fall in the lower half.
        let count = (1u64 << 63) + (1 << 62);
        let mut rng = Rng::new(0);
        let draws = 100_000;
        let lower = (0..draws).filter(|_| rng.below(count) < count / 2).count();
        assert!((49_000..51_000).contains(&lower), "{lower}");
    }

    #[test]
    fn small_ranges_cover_each_value_evenly() {
        let mut rng = Rng::new(7);
        let mut seen = [0u32; 6];
        for _ in 0..60_000 {
            seen[rng.range(1..=6usize) - 1] += 1;
        }
        assert!(seen.iter().all(|n| (9_600..10_400).contains(n)), "{seen:?}");
    }

    #[test]
    fn ranges_reach_both_ends() {
        let mut rng = Rng::new(3);
        let values: alloc::vec::Vec<i8> = (0..5000).map(|_| rng.range(..)).collect();
        assert!(values.contains(&i8::MIN) && values.contains(&i8::MAX));
        assert!((0..100).all(|_| (-2..3).contains(&rng.range(-2..3))));
        assert_eq!(rng.range(u64::MAX..), u64::MAX);
        assert_eq!(rng.range(5..6), 5);
        rng.range::<u64>(..);
        rng.range::<i64>(..);
        let high = 1.0f32.next_up();
        assert!((0..100).all(|_| rng.range_f32(1.0, high) == 1.0));
    }

    #[test]
    #[should_panic = "empty range"]
    fn empty_range_is_an_error() {
        Rng::new(0).range(3..3);
    }

    #[test]
    fn choices_follow_their_weights() {
        let mut rng = Rng::new(11);
        assert_eq!(rng.pick::<u8>(&[]), None);
        assert_eq!(rng.weighted(&[0, 0]), None);
        assert!(!rng.chance(0.0) && rng.chance(1.0));
        let mut seen = [0u32; 3];
        for _ in 0..40_000 {
            seen[rng.weighted(&[1, 0, 3]).unwrap()] += 1;
        }
        assert!(
            seen[1] == 0 && (9_600..10_400).contains(&seen[0]),
            "{seen:?}"
        );
    }

    #[test]
    fn shuffle_makes_each_order_equally_likely() {
        let mut rng = Rng::new(5);
        let mut seen = std::collections::HashMap::new();
        for _ in 0..60_000 {
            let mut items = [0, 1, 2];
            rng.shuffle(&mut items);
            *seen.entry(items).or_insert(0u32) += 1;
        }
        assert_eq!(seen.len(), 6);
        assert!(
            seen.values().all(|n| (9_600..10_400).contains(n)),
            "{seen:?}"
        );
    }
}
