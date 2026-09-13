//! Stable entity ids: references between entities that survive scene files and saves.
//!
//! Every scene entity has a [`SceneId`]. Authored ids come from the scene file
//! (`EntityDesc::id`, assigned by the editor) and are below [`RUNTIME_IDS_START`]; entities
//! without one (old scenes, prefab children, entities spawned while playing) get an id from
//! [`EntityMap`] at or above it. Saves store both kinds, so references to either survive a
//! load. Ids stay below 2^53 so scene files can write them as plain numbers.

use std::collections::HashMap;

use ackee_ecs::{Component, Entity, World};

/// The first id the engine hands out. Authored ids are smaller.
pub const RUNTIME_IDS_START: u64 = 1 << 40;

/// An entity's stable id. Never zero, which means "no entity" in scene files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneId(pub u64);

impl Component for SceneId {}

/// Finds entities by [`SceneId`]. Store it as a world resource.
#[derive(Debug, Clone, Default)]
pub struct EntityMap {
    entities: HashMap<u64, Entity>,
    next_runtime: u64,
}

impl EntityMap {
    /// The live entity with `id`.
    pub fn entity(&self, world: &World, id: u64) -> Option<Entity> {
        let entity = *self.entities.get(&id)?;
        (world.get::<SceneId>(entity) == Some(&SceneId(id))).then_some(entity)
    }

    /// Makes sure [`EntityMap::allocate`] never returns `id`.
    pub fn reserve(&mut self, id: u64) {
        if id >= RUNTIME_IDS_START {
            self.next_runtime = self.next_runtime.max(id - RUNTIME_IDS_START + 1);
        }
    }

    /// A fresh runtime id.
    pub fn allocate(&mut self) -> u64 {
        let id = RUNTIME_IDS_START + self.next_runtime;
        self.next_runtime += 1;
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.entities.remove(&id);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Gives `entity` the id `requested` (when set and not used by another live entity) or a
/// fresh runtime id, and returns it.
pub fn assign_scene_id(world: &mut World, entity: Entity, requested: Option<u64>) -> u64 {
    if world.resource::<EntityMap>().is_none() {
        world.insert_resource(EntityMap::default());
    }
    let map = world.resource::<EntityMap>().expect("inserted above");
    let id = match requested.filter(|&id| id != 0) {
        Some(id) if map.entity(world, id).is_none_or(|other| other == entity) => {
            world
                .resource_mut::<EntityMap>()
                .expect("inserted above")
                .reserve(id);
            id
        }
        Some(id) => {
            ackee_core::log::warn!(
                id,
                "two scene entities have the same id; giving one a new id"
            );
            world
                .resource_mut::<EntityMap>()
                .expect("inserted above")
                .allocate()
        }
        None => world
            .resource_mut::<EntityMap>()
            .expect("inserted above")
            .allocate(),
    };
    if let Some(SceneId(old)) = world.get::<SceneId>(entity).copied()
        && let Some(map) = world.resource_mut::<EntityMap>()
    {
        map.remove(old);
    }
    let _ = world.insert(entity, SceneId(id));
    world
        .resource_mut::<EntityMap>()
        .expect("inserted above")
        .entities
        .insert(id, entity);
    id
}

/// The live entity with `id`.
pub fn entity_for_id(world: &World, id: u64) -> Option<Entity> {
    world.resource::<EntityMap>()?.entity(world, id)
}

/// The id of a live entity.
pub fn scene_id_of(world: &World, entity: Entity) -> Option<u64> {
    world.get::<SceneId>(entity).map(|id| id.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_kept_unique_and_found_again() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        assert_eq!(assign_scene_id(&mut world, a, Some(7)), 7);
        // Taken by `a`: `b` gets a runtime id.
        let b_id = assign_scene_id(&mut world, b, Some(7));
        assert!(b_id >= RUNTIME_IDS_START);
        // A loaded runtime id moves the allocator past it.
        assert_eq!(
            assign_scene_id(&mut world, c, Some(RUNTIME_IDS_START + 10)),
            RUNTIME_IDS_START + 10
        );
        let d = world.spawn();
        assert_eq!(assign_scene_id(&mut world, d, None), RUNTIME_IDS_START + 11);
        assert_eq!(entity_for_id(&world, 7), Some(a));
        assert_eq!(entity_for_id(&world, b_id), Some(b));
        assert_eq!(scene_id_of(&world, c), Some(RUNTIME_IDS_START + 10));
        world.despawn(a);
        assert_eq!(entity_for_id(&world, 7), None);
        assert_eq!(entity_for_id(&world, 0), None);
    }
}
