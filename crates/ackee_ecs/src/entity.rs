//! Entity ids and their allocator.

use std::fmt;

use crate::archetype::ArchetypeId;

/// A generational entity id. Plain data, safe to pass across the C ABI.
///
/// `repr(C)`: an archetype's entity list crosses the ABI as an array of `AckeeEntity`
/// (`{ index, generation }`, two `u32`s), so the layout is pinned to match (Phase 26).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    pub const fn index(self) -> u32 {
        self.index
    }

    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Packs the entity into a `u64` (`generation << 32 | index`).
    pub const fn to_bits(self) -> u64 {
        ((self.generation as u64) << 32) | self.index as u64
    }

    /// Inverse of [`Entity::to_bits`]. The result may refer to a dead entity.
    pub const fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
        }
    }
}

impl fmt::Debug for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Entity({}v{})", self.index, self.generation)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntityLocation {
    pub(crate) archetype: ArchetypeId,
    pub(crate) row: usize,
}

#[derive(Debug)]
struct EntityMeta {
    generation: u32,
    location: Option<EntityLocation>,
}

#[derive(Debug, Default)]
pub(crate) struct Entities {
    meta: Vec<EntityMeta>,
    free: Vec<u32>,
    len: usize,
    /// How many entities have ever been freed.
    freed: u64,
}

impl Entities {
    /// Allocates an id. The entity is not alive until `set_location` is called.
    pub(crate) fn alloc(&mut self) -> Entity {
        self.len += 1;
        if let Some(index) = self.free.pop() {
            let generation = self.meta[index as usize].generation;
            return Entity { index, generation };
        }
        let index = u32::try_from(self.meta.len()).expect("too many entities");
        self.meta.push(EntityMeta {
            generation: 1,
            location: None,
        });
        Entity {
            index,
            generation: 1,
        }
    }

    pub(crate) fn free(&mut self, entity: Entity) {
        let meta = &mut self.meta[entity.index as usize];
        debug_assert_eq!(meta.generation, entity.generation);
        meta.location = None;
        meta.generation = meta.generation.wrapping_add(1);
        self.len -= 1;
        self.freed += 1;
        // Retire the slot rather than let its generation wrap back to a used value.
        if meta.generation != 0 {
            self.free.push(entity.index);
        }
    }

    pub(crate) fn location(&self, entity: Entity) -> Option<EntityLocation> {
        let meta = self.meta.get(entity.index as usize)?;
        if meta.generation == entity.generation {
            meta.location
        } else {
            None
        }
    }

    pub(crate) fn set_location(&mut self, entity: Entity, location: EntityLocation) {
        let meta = &mut self.meta[entity.index as usize];
        debug_assert_eq!(meta.generation, entity.generation);
        meta.location = Some(location);
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn freed(&self) -> u64 {
        self.freed
    }
}
