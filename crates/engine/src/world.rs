//! A compact component store with generational handles and explicit system order.
use alloc::{boxed::Box, vec::Vec};
use core::any::{Any, TypeId};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}
impl Entity {
    /// Rebuilds a handle that was stored as plain numbers.
    #[cfg(feature = "3d")]
    pub(crate) fn from_parts(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }
    pub fn index(self) -> u32 {
        self.index
    }
    pub fn generation(self) -> u32 {
        self.generation
    }
}
struct Slot {
    generation: u32,
    alive: bool,
}
trait Erased: Any {
    fn clear(&mut self, index: usize);
}
struct Store<T>(Vec<Option<T>>);
impl<T: 'static> Erased for Store<T> {
    fn clear(&mut self, index: usize) {
        if let Some(item) = self.0.get_mut(index) {
            *item = None
        }
    }
}
impl dyn Erased {
    fn typed<T: 'static>(&self) -> &Store<T> {
        (self as &dyn Any)
            .downcast_ref()
            .expect("component type indexed by TypeId")
    }
    fn typed_mut<T: 'static>(&mut self) -> &mut Store<T> {
        (self as &mut dyn Any)
            .downcast_mut()
            .expect("component type indexed by TypeId")
    }
}
#[derive(Default)]
pub struct World {
    #[cfg(feature = "3d")]
    pub(crate) aa: Option<scene::AntiAliasing>,
    slots: Vec<Slot>,
    free: Vec<u32>,
    stores: Vec<(TypeId, Box<dyn Erased>)>,
    len: usize,
}
impl World {
    /// Override the scene's native AA until changed or cleared.
    #[cfg(feature = "3d")]
    pub fn set_anti_aliasing(&mut self, mode: scene::AntiAliasing) {
        self.aa = Some(mode);
    }
    #[cfg(feature = "3d")]
    pub fn clear_anti_aliasing_override(&mut self) {
        self.aa = None;
    }
    #[cfg(feature = "3d")]
    pub fn anti_aliasing_override(&self) -> Option<scene::AntiAliasing> {
        self.aa
    }

    pub fn spawn(&mut self) -> Entity {
        let index = self.free.pop().unwrap_or_else(|| {
            let id = self.slots.len().try_into().expect("entity limit exceeded");
            self.slots.push(Slot {
                generation: 1,
                alive: false,
            });
            id
        });
        let slot = &mut self.slots[index as usize];
        slot.alive = true;
        self.len += 1;
        Entity {
            index,
            generation: slot.generation,
        }
    }
    pub fn contains(&self, e: Entity) -> bool {
        self.slots
            .get(e.index as usize)
            .is_some_and(|s| s.alive && s.generation == e.generation)
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn despawn(&mut self, e: Entity) -> bool {
        if !self.contains(e) {
            return false;
        }
        let slot = &mut self.slots[e.index as usize];
        slot.alive = false;
        for (_, store) in &mut self.stores {
            store.clear(e.index as usize);
        }
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(e.index);
        }
        self.len -= 1;
        true
    }
    fn store<T: 'static>(&self) -> Option<usize> {
        self.stores
            .iter()
            .position(|(ty, _)| *ty == TypeId::of::<T>())
    }
    pub fn insert<T: 'static>(&mut self, e: Entity, value: T) -> Result<Option<T>, T> {
        if !self.contains(e) {
            return Err(value);
        }
        let i = self.store::<T>().unwrap_or_else(|| {
            self.stores
                .push((TypeId::of::<T>(), Box::new(Store::<T>(Vec::new()))));
            self.stores.len() - 1
        });
        let cells = &mut self.stores[i].1.typed_mut::<T>().0;
        let index = e.index as usize;
        if cells.len() <= index {
            cells.resize_with(index + 1, || None)
        }
        Ok(cells[index].replace(value))
    }
    pub fn get<T: 'static>(&self, e: Entity) -> Option<&T> {
        if !self.contains(e) {
            return None;
        }
        self.stores[self.store::<T>()?]
            .1
            .typed::<T>()
            .0
            .get(e.index as usize)?
            .as_ref()
    }
    fn cell_mut<T: 'static>(&mut self, e: Entity) -> Option<&mut Option<T>> {
        if !self.contains(e) {
            return None;
        }
        let i = self.store::<T>()?;
        self.stores[i]
            .1
            .typed_mut::<T>()
            .0
            .get_mut(e.index as usize)
    }
    pub fn get_mut<T: 'static>(&mut self, e: Entity) -> Option<&mut T> {
        self.cell_mut(e)?.as_mut()
    }
    pub fn remove<T: 'static>(&mut self, e: Entity) -> Option<T> {
        self.cell_mut(e)?.take()
    }
    pub fn iter<T: 'static>(&self) -> impl Iterator<Item = (Entity, &T)> {
        let cells = self
            .store::<T>()
            .map_or(&[][..], |i| self.stores[i].1.typed::<T>().0.as_slice());
        cells.iter().enumerate().filter_map(|(i, v)| {
            Some((
                Entity {
                    index: i as u32,
                    generation: self.slots[i].generation,
                },
                v.as_ref()?,
            ))
        })
    }
    pub fn each_mut<T: 'static>(&mut self, mut f: impl FnMut(Entity, &mut T)) {
        let Some(i) = self.store::<T>() else { return };
        for (i, cell) in self.stores[i].1.typed_mut::<T>().0.iter_mut().enumerate() {
            if let Some(v) = cell {
                f(
                    Entity {
                        index: i as u32,
                        generation: self.slots[i].generation,
                    },
                    v,
                )
            }
        }
    }
    /// Join two different component types in slot order. The second is writable.
    pub fn join<A: 'static, B: 'static>(&mut self, mut f: impl FnMut(Entity, &A, &mut B)) {
        let (Some(a), Some(b)) = (self.store::<A>(), self.store::<B>()) else {
            return;
        };
        let Ok([a, b]) = self.stores.get_disjoint_mut([a, b]) else {
            return;
        };
        for (i, (a, b)) in
            a.1.typed::<A>()
                .0
                .iter()
                .zip(&mut b.1.typed_mut::<B>().0)
                .enumerate()
        {
            if let (Some(a), Some(b)) = (a, b) {
                f(
                    Entity {
                        index: i as u32,
                        generation: self.slots[i].generation,
                    },
                    a,
                    b,
                );
            }
        }
    }
}
pub type System<I> = fn(&mut World, &I);
pub struct Schedule<I> {
    systems: Vec<System<I>>,
}
impl<I> Default for Schedule<I> {
    fn default() -> Self {
        Self {
            systems: Vec::new(),
        }
    }
}
impl<I> Schedule<I> {
    pub fn add(&mut self, system: System<I>) {
        self.systems.push(system);
    }
    pub fn run(&self, world: &mut World, input: &I) {
        for system in &self.systems {
            system(world, input)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_handle_never_hits_reused_slot() {
        let mut w = World::default();
        let a = w.spawn();
        w.insert(a, 1u16).unwrap();
        assert!(w.despawn(a));
        assert!(!w.despawn(a));
        let b = w.spawn();
        assert_eq!(a.index(), b.index());
        assert!(w.get::<u16>(b).is_none());
        assert!(w.insert(a, 7u16).is_err());
        w.insert(b, 5u16).unwrap();
        assert_eq!(w.iter::<u16>().collect::<Vec<_>>(), [(b, &5)]);
    }
    #[test]
    fn deterministic_order() {
        let mut w = World::default();
        let b = w.spawn();
        w.insert(b, 7u8).unwrap();
        w.insert(b, 1i32).unwrap();
        let mut systems = Schedule::<i32>::default();
        systems.add(|world, dt| world.join::<u8, i32>(|_, v, p| *p += i32::from(*v) * dt));
        systems.add(|world, _| world.each_mut::<i32>(|_, p| *p *= 2));
        systems.run(&mut w, &3);
        assert_eq!(w.remove::<i32>(b), Some(44));
    }
}
