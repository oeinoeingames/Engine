//! Generational handles and the storage behind them.

use alloc::vec::Vec;

macro_rules! handle {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        /// Ordering compares the slot index first.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name {
            index: u32,
            generation: u32,
        }

        impl $name {
            /// The storage slot, reused after removal.
            pub fn index(self) -> usize {
                self.index as usize
            }

            pub fn generation(self) -> u32 {
                self.generation
            }

            pub(super) fn from_slot((index, generation): (u32, u32)) -> Self {
                Self { index, generation }
            }

            pub(super) fn slot(self) -> (u32, u32) {
                (self.index, self.generation)
            }

            pub(super) fn bits(self) -> u64 {
                u64::from(self.generation) << 32 | u64::from(self.index)
            }
        }
    };
}

handle!(
    /// A collider handle. Removed handles never resolve again.
    ColliderId
);
handle!(
    /// A rigid body handle.
    BodyId
);
handle!(
    /// A joint handle.
    JointId
);

#[derive(Clone)]
pub(super) struct Arena<T> {
    slots: Vec<(u32, Option<T>)>,
    free: Vec<u32>,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Arena<T> {
    pub fn insert(&mut self, value: T) -> (u32, u32) {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.1 = Some(value);
            (index, slot.0)
        } else {
            self.slots.push((1, Some(value)));
            ((self.slots.len() - 1) as u32, 1)
        }
    }

    pub fn get(&self, (index, generation): (u32, u32)) -> Option<&T> {
        let slot = self.slots.get(index as usize)?;
        (slot.0 == generation).then_some(slot.1.as_ref()).flatten()
    }

    pub fn get_mut(&mut self, (index, generation): (u32, u32)) -> Option<&mut T> {
        let slot = self.slots.get_mut(index as usize)?;
        (slot.0 == generation).then_some(slot.1.as_mut()).flatten()
    }

    /// The live value in a slot, whatever its generation.
    pub fn at(&self, index: u32) -> Option<&T> {
        self.slots.get(index as usize)?.1.as_ref()
    }

    pub fn generation(&self, index: u32) -> u32 {
        self.slots[index as usize].0
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn remove(&mut self, (index, generation): (u32, u32)) -> Option<T> {
        let slot = self.slots.get_mut(index as usize)?;
        if slot.0 != generation {
            return None;
        }
        let value = slot.1.take()?;
        // A slot whose generations are exhausted is retired.
        if let Some(next) = slot.0.checked_add(1) {
            slot.0 = next;
            self.free.push(index);
        }
        Some(value)
    }

    pub fn iter(&self) -> impl Iterator<Item = ((u32, u32), &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.1.as_ref().map(|value| ((i as u32, slot.0), value)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = ((u32, u32), &mut T)> {
        self.slots.iter_mut().enumerate().filter_map(|(i, slot)| {
            let generation = slot.0;
            slot.1.as_mut().map(|value| ((i as u32, generation), value))
        })
    }
}
