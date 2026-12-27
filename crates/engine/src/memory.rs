//! Explicit memory accounting for small hosts. Budgets never reserve virtual memory.
use alloc::{collections::BTreeMap, vec::Vec};

pub const MIB: usize = 1 << 20;
pub const SWITCH_TEST_LIMIT: usize = 2048 * MIB;

unsafe extern "C" {
    fn engine_reserve(
        base: usize,
        capacity: usize,
        used: *mut usize,
        size: usize,
        alignment: usize,
    ) -> usize;
}

/// Per-frame scratchpad. References cannot escape a reset.
pub struct FrameArena {
    storage: Vec<u8>,
    used: usize,
    peak: usize,
}
impl FrameArena {
    pub fn new(capacity: usize) -> Option<Self> {
        let mut storage = Vec::new();
        storage.try_reserve_exact(capacity).ok()?;
        storage.resize(capacity, 0);
        Some(Self {
            storage,
            used: 0,
            peak: 0,
        })
    }
    pub fn reserve(&mut self, size: usize, alignment: usize) -> Option<&mut [u8]> {
        // SAFETY: Zig only advances the cursor on success and never dereferences base.
        let start = unsafe {
            engine_reserve(
                self.storage.as_ptr() as usize,
                self.storage.len(),
                &mut self.used,
                size,
                alignment,
            )
        };
        if start == usize::MAX {
            return None;
        }
        self.peak = self.peak.max(self.used);
        Some(&mut self.storage[start..self.used])
    }
    pub fn reset(&mut self) {
        self.used = 0
    }
    pub fn used(&self) -> usize {
        self.used
    }
    pub fn peak(&self) -> usize {
        self.peak
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warning,
    Critical,
}
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub limit: usize,
    pub safety: usize,
    pub cache: usize,
    stable_updates: u32,
}
impl Budget {
    /// Explicit cap or half of reported RAM capped at 8 GiB, keeping 3/16 in reserve.
    pub fn new(limit: usize) -> Self {
        let safety = limit / 16 * 3;
        Self {
            limit,
            safety,
            cache: limit / 8,
            stable_updates: 0,
        }
    }
    pub fn adaptive(physical: usize) -> Self {
        Self::new(if physical == 0 {
            SWITCH_TEST_LIMIT
        } else {
            (physical / 2).min(MIB.saturating_mul(8192))
        })
    }
    pub fn usable(&self) -> usize {
        self.limit - self.safety
    }
    pub fn fits(&self, resident: usize, incoming: usize) -> bool {
        resident
            .checked_add(incoming)
            .is_some_and(|n| n <= self.usable())
    }
    /// Call at 1 Hz. Grow gradually only after five consecutive comfortable samples.
    pub fn update(&mut self, required: usize, available: usize, pressure: Pressure) -> usize {
        let free = self.usable().saturating_sub(required);
        let max = free.min(self.limit / 8 * 3);
        let target = match pressure {
            Pressure::Critical => 0,
            Pressure::Warning => max.min(self.cache / 2),
            Pressure::Normal => max.min(available / 3),
        };
        if target <= self.cache {
            self.stable_updates = 0;
            self.cache = target;
        } else {
            self.stable_updates += 1;
            if self.stable_updates >= 5 {
                self.cache = target.min(self.cache.saturating_add(self.limit / 32));
                self.stable_updates = 0;
            }
        }
        self.cache
    }
}

struct Item<T> {
    value: T,
    bytes: usize,
    used: u64,
    pinned: bool,
}
/// Byte-bounded LRU. Required assets may be pinned. Admission is transactional.
pub struct Cache<T> {
    entries: BTreeMap<u64, Item<T>>,
    limit: usize,
    used: usize,
    pinned: usize,
    clock: u64,
    evictions: u64,
}
impl<T> Cache<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            limit,
            used: 0,
            pinned: 0,
            clock: 0,
            evictions: 0,
        }
    }
    pub fn get(&mut self, id: u64) -> Option<&T> {
        let item = self.entries.get_mut(&id)?;
        self.clock = self.clock.saturating_add(1);
        item.used = self.clock;
        Some(&item.value)
    }
    pub fn insert(&mut self, id: u64, value: T, bytes: usize, pinned: bool) -> Result<(), T> {
        let existing_pin = self
            .entries
            .get(&id)
            .filter(|i| i.pinned)
            .map_or(0, |i| i.bytes);
        if bytes > self.limit.saturating_sub(self.pinned - existing_pin) {
            return Err(value);
        }
        self.remove(id);
        self.evict_to(self.limit - bytes);
        self.clock = self.clock.saturating_add(1);
        self.entries.insert(
            id,
            Item {
                value,
                bytes,
                used: self.clock,
                pinned,
            },
        );
        self.used += bytes;
        if pinned {
            self.pinned += bytes;
        }
        Ok(())
    }
    pub fn remove(&mut self, id: u64) -> Option<T> {
        let item = self.entries.remove(&id)?;
        self.used -= item.bytes;
        if item.pinned {
            self.pinned -= item.bytes
        }
        Some(item.value)
    }
    fn evict_to(&mut self, target: usize) {
        while self.used > target {
            let Some((&id, _)) = self
                .entries
                .iter()
                .filter(|(_, v)| !v.pinned)
                .min_by_key(|(_, v)| v.used)
            else {
                break;
            };
            self.remove(id);
            self.evictions += 1;
        }
    }
    pub fn resize(&mut self, limit: usize) -> bool {
        self.limit = limit.max(self.pinned);
        self.evict_to(self.limit);
        self.limit == limit
    }
    pub fn used(&self) -> usize {
        self.used
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn evictions(&self) -> u64 {
        self.evictions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arena() {
        let mut arena = FrameArena::new(64).unwrap();
        assert_eq!(arena.reserve(13, 16).unwrap().as_ptr() as usize % 16, 0);
        let before = arena.used();
        assert!(arena.reserve(1, 3).is_none());
        assert!(arena.reserve(usize::MAX, 4).is_none());
        assert_eq!(arena.used(), before);
        arena.reset();
        assert_eq!(arena.peak(), before);
        assert_eq!(arena.used(), 0);
    }
    #[test]
    fn cache_transaction() {
        let mut c = Cache::new(10);
        c.insert(1, "base", 4, true).unwrap();
        c.insert(2, "a", 3, false).unwrap();
        c.insert(3, "b", 3, false).unwrap();
        c.get(2);
        assert!(c.insert(2, "x", 7, false).is_err());
        assert_eq!(c.used(), 10);
        c.insert(4, "d", 3, false).unwrap();
        assert!(c.get(3).is_none());
        assert_eq!(c.get(2), Some(&"a"));
        assert!(!c.resize(0));
        assert_eq!((c.evictions(), c.used()), (3, 4));
        assert_eq!(c.get(1), Some(&"base"));
    }
    #[test]
    fn pressure_reduces_cache_and_recovers_slowly() {
        let mut b = Budget::new(SWITCH_TEST_LIMIT);
        assert_eq!(b.usable(), 1664 * MIB);
        assert!(!b.fits(usize::MAX, 1));
        assert_eq!(b.update(128 * MIB, 1024 * MIB, Pressure::Critical), 0);
        for _ in 0..4 {
            assert_eq!(b.update(128 * MIB, 1024 * MIB, Pressure::Normal), 0);
        }
        assert_eq!(b.update(128 * MIB, 1024 * MIB, Pressure::Normal), 64 * MIB);
        assert_eq!(b.update(128 * MIB, 1024 * MIB, Pressure::Warning), 32 * MIB);
    }
}

/// The available field includes reclaimable pages. It is an estimate, not a reservation.
#[derive(Clone, Copy, Debug)]
pub struct MemorySample {
    pub physical: usize,
    pub available: usize,
    pub footprint: usize,
}
impl MemorySample {
    pub fn pressure(self, budget: &Budget) -> Pressure {
        if self.available < self.physical / 32 || self.footprint > budget.usable() {
            Pressure::Critical
        } else if self.available < self.physical / 10 || self.footprint > budget.usable() / 4 * 3 {
            Pressure::Warning
        } else {
            Pressure::Normal
        }
    }
    #[cfg(any(
        all(any(target_os = "macos", windows), feature = "host"),
        target_os = "none"
    ))]
    pub fn current() -> Option<Self> {
        unsafe extern "C" {
            fn engine_memory_sample(physical: *mut u64, available: *mut u64, footprint: *mut u64);
        }
        let (mut physical, mut available, mut footprint) = (0, 0, 0);
        // SAFETY: the host writes exactly three independent, non-retained u64 outputs.
        unsafe {
            engine_memory_sample(&mut physical, &mut available, &mut footprint);
        }
        (physical != 0).then_some(Self {
            physical: physical as usize,
            available: available as usize,
            footprint: footprint as usize,
        })
    }
    #[cfg(not(any(
        all(any(target_os = "macos", windows), feature = "host"),
        target_os = "none"
    )))]
    pub fn current() -> Option<Self> {
        None
    }
}
