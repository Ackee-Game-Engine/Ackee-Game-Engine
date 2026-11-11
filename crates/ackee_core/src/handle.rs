//! Generational handles and a pool that hands them out.
//!
//! A [`Handle`] is an index plus a generation. When a slot is freed and reused,
//! its generation changes, so stale handles are detected instead of silently
//! pointing at a different object. Handles are plain data (two `u32`s), which
//! makes them safe to pass across the C ABI to gameplay modules.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

/// A typed, generational reference to a value stored in a [`Pool`].
pub struct Handle<T> {
    index: u32,
    generation: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Handle<T> {
    /// Builds a handle from its raw parts, e.g. when receiving it over FFI.
    pub const fn from_raw_parts(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            _marker: PhantomData,
        }
    }

    /// Slot index inside the pool.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Generation of the slot when this handle was created. Never 0 for live handles.
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Packs the handle into a single `u64` (`generation << 32 | index`).
    pub const fn to_bits(self) -> u64 {
        ((self.generation as u64) << 32) | self.index as u64
    }

    /// Inverse of [`Handle::to_bits`].
    pub const fn from_bits(bits: u64) -> Self {
        Self::from_raw_parts(bits as u32, (bits >> 32) as u32)
    }
}

// Manual impls so `T` does not need to implement these traits.
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Handle<T> {}
impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}
impl<T> Eq for Handle<T> {}
impl<T> Hash for Handle<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_bits().hash(state);
    }
}
impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Handle<{}>({}v{})",
            short_type_name::<T>(),
            self.index,
            self.generation
        )
    }
}

fn short_type_name<T>() -> &'static str {
    let full = std::any::type_name::<T>();
    full.rsplit("::").next().unwrap_or(full)
}

struct Slot<T> {
    /// Odd generations are occupied, even generations are free. Starts at 0 (free).
    generation: u32,
    value: Option<T>,
}

/// A slot map: stores values and hands out [`Handle`]s to them.
pub struct Pool<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    len: usize,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// A copy with the same handles: every live value cloned into the slot it was in, and the
/// same slots free, so a handle into the original is a handle into the copy.
impl<T: Clone> Clone for Pool<T> {
    fn clone(&self) -> Self {
        Self {
            slots: self
                .slots
                .iter()
                .map(|slot| Slot {
                    generation: slot.generation,
                    value: slot.value.clone(),
                })
                .collect(),
            free: self.free.clone(),
            len: self.len,
        }
    }
}

impl<T> fmt::Debug for Pool<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pool")
            .field("len", &self.len)
            .field("capacity", &self.slots.len())
            .finish()
    }
}

impl<T> Pool<T> {
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            len: 0,
        }
    }

    /// Number of live values.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The slot index the next [`Pool::insert`] will hand out, for a value that has to know
    /// its own slot before it is stored (the renderer's material table, ADR 0069).
    pub fn next_index(&self) -> u32 {
        match self.free.last() {
            Some(&index) => index,
            None => u32::try_from(self.slots.len()).expect("Pool exceeded u32::MAX slots"),
        }
    }

    /// Stores `value` and returns a handle to it.
    pub fn insert(&mut self, value: T) -> Handle<T> {
        self.len += 1;
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.generation += 1;
            slot.value = Some(value);
            return Handle::from_raw_parts(index, slot.generation);
        }
        let index = u32::try_from(self.slots.len()).expect("Pool exceeded u32::MAX slots");
        self.slots.push(Slot {
            generation: 1,
            value: Some(value),
        });
        Handle::from_raw_parts(index, 1)
    }

    /// Removes and returns the value, or `None` if the handle is stale.
    pub fn remove(&mut self, handle: Handle<T>) -> Option<T> {
        let slot = self.live_slot_mut(handle)?;
        let value = slot.value.take();
        slot.generation += 1;
        // A slot close to wrapping its generation is retired instead of reused,
        // so an old handle can never become valid again.
        let reusable = slot.generation < u32::MAX - 1;
        self.len -= 1;
        if reusable {
            self.free.push(handle.index);
        }
        value
    }

    pub fn contains(&self, handle: Handle<T>) -> bool {
        self.get(handle).is_some()
    }

    pub fn get(&self, handle: Handle<T>) -> Option<&T> {
        let slot = self.slots.get(handle.index as usize)?;
        if slot.generation == handle.generation {
            slot.value.as_ref()
        } else {
            None
        }
    }

    pub fn get_mut(&mut self, handle: Handle<T>) -> Option<&mut T> {
        self.live_slot_mut(handle)?.value.as_mut()
    }

    /// Iterates over all live values with their handles.
    pub fn iter(&self) -> impl Iterator<Item = (Handle<T>, &T)> {
        self.slots.iter().enumerate().filter_map(|(i, slot)| {
            slot.value
                .as_ref()
                .map(|v| (Handle::from_raw_parts(i as u32, slot.generation), v))
        })
    }

    fn live_slot_mut(&mut self, handle: Handle<T>) -> Option<&mut Slot<T>> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        (slot.generation == handle.generation && slot.value.is_some()).then_some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_index_is_the_slot_insert_hands_out() {
        let mut pool = Pool::new();
        assert_eq!(pool.next_index(), 0);
        let a = pool.insert(1);
        assert_eq!(pool.next_index(), 1);
        let b = pool.insert(2);
        pool.remove(a);
        assert_eq!(pool.next_index(), a.index());
        assert_eq!(pool.insert(3).index(), a.index());
        assert_eq!(pool.next_index(), b.index() + 1);
    }

    #[test]
    fn insert_get_remove() {
        let mut pool = Pool::new();
        let a = pool.insert("a");
        let b = pool.insert("b");
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(a), Some(&"a"));
        assert_eq!(pool.remove(a), Some("a"));
        assert_eq!(pool.get(a), None);
        assert_eq!(pool.remove(a), None, "double remove must be rejected");
        assert_eq!(pool.get(b), Some(&"b"));
        assert_eq!(pool.len(), 1);
    }

    #[test]
    fn stale_handle_does_not_alias_reused_slot() {
        let mut pool = Pool::new();
        let old = pool.insert(1);
        pool.remove(old);
        let new = pool.insert(2);
        assert_eq!(old.index(), new.index(), "slot should be reused");
        assert_ne!(old, new);
        assert_eq!(pool.get(old), None);
        assert_eq!(pool.get_mut(old), None);
        assert_eq!(pool.get(new), Some(&2));
    }

    #[test]
    fn bits_round_trip() {
        let h = Handle::<u8>::from_raw_parts(7, 42);
        assert_eq!(Handle::<u8>::from_bits(h.to_bits()), h);
        assert_eq!(format!("{h:?}"), "Handle<u8>(7v42)");
    }

    #[test]
    fn a_clone_keeps_the_handles() {
        let mut pool = Pool::new();
        let a = pool.insert(1);
        let b = pool.insert(2);
        pool.remove(a);
        let mut copy = pool.clone();
        assert_eq!(copy.get(b), Some(&2));
        assert_eq!(copy.get(a), None);
        // The copy hands out the slot the original freed, as the original would.
        let c = copy.insert(3);
        assert_eq!(c, pool.insert(3));
        assert_eq!(copy.len(), pool.len());
    }

    #[test]
    fn iter_skips_removed() {
        let mut pool = Pool::new();
        let handles: Vec<_> = (0..5).map(|i| pool.insert(i)).collect();
        pool.remove(handles[1]);
        pool.remove(handles[3]);
        let values: Vec<_> = pool.iter().map(|(_, v)| *v).collect();
        assert_eq!(values, [0, 2, 4]);
    }
}
