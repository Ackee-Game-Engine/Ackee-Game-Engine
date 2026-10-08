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

/// How far an added scene's ids are shifted (Phase 43a). Scene `n` added to the world (from 1)
/// keeps its entities' ids in `[n << 43, (n + 1) << 43)`: its authored id `x` becomes
/// `(n << 43) | x`, and the entities its load spawns without one count up from
/// `(n << 43) | RUNTIME_IDS_START`. Two scenes written by different people can both have an
/// entity 7, and which scene an entity came from is in its id. Below `1 << 53`, as every id is,
/// for 1023 added scenes.
pub const NAMESPACE_SHIFT: u32 = 43;

/// The most scenes that can be added at once.
pub const MAX_NAMESPACES: u64 = (1 << (53 - NAMESPACE_SHIFT)) - 1;

/// The id an authored id `id` of the scene in `namespace` has in the world: itself in the main
/// scene (namespace 0), shifted into the namespace in an added one. Ids that are not authored
/// (0, runtime and already-namespaced ones) are left as they are.
pub fn namespaced(id: u64, namespace: u64) -> u64 {
    if namespace == 0 || id == 0 || id >= RUNTIME_IDS_START {
        id
    } else {
        (namespace << NAMESPACE_SHIFT) | id
    }
}

/// The namespace an id belongs to: 0 for the main scene and the game's own entities.
pub fn namespace_of(id: u64) -> u64 {
    id >> NAMESPACE_SHIFT
}

/// While an added scene spawns: its namespace, and the next of its own ids for entities without
/// an authored one. A world resource, there only for the length of the spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawningNamespace {
    pub namespace: u64,
    pub next: u64,
}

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

    /// Makes sure [`EntityMap::allocate`] never returns `id`. Ids in an added scene's
    /// namespace are that scene's own and never collide with runtime ones.
    pub fn reserve(&mut self, id: u64) {
        if (RUNTIME_IDS_START..(1 << NAMESPACE_SHIFT)).contains(&id) {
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
    // An added scene spawning: its authored ids go into its namespace, and an entity without
    // one takes the next of the namespace's own.
    let requested = match world.resource_mut::<SpawningNamespace>() {
        Some(spawning) => Some(match requested.filter(|&id| id != 0) {
            Some(id) => namespaced(id, spawning.namespace),
            None => {
                let id =
                    (spawning.namespace << NAMESPACE_SHIFT) | (RUNTIME_IDS_START + spawning.next);
                spawning.next += 1;
                id
            }
        }),
        None => requested,
    };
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
    fn added_scenes_keep_their_ids_apart() {
        let mut world = World::new();
        let main = world.spawn();
        assert_eq!(assign_scene_id(&mut world, main, Some(7)), 7);
        world.insert_resource(SpawningNamespace {
            namespace: 2,
            next: 0,
        });
        let added = world.spawn();
        let id = assign_scene_id(&mut world, added, Some(7));
        assert_eq!(
            id,
            (2 << NAMESPACE_SHIFT) | 7,
            "the same authored id, another entity"
        );
        assert_eq!(namespace_of(id), 2);
        let unnamed = world.spawn();
        let id = assign_scene_id(&mut world, unnamed, None);
        assert_eq!(id, (2 << NAMESPACE_SHIFT) | RUNTIME_IDS_START);
        world.remove_resource::<SpawningNamespace>();
        // The game's own entities still count from the start of the runtime range.
        let later = world.spawn();
        assert_eq!(assign_scene_id(&mut world, later, None), RUNTIME_IDS_START);
        assert_eq!(
            entity_for_id(&world, (2 << NAMESPACE_SHIFT) | 7),
            Some(added)
        );
        assert_eq!(entity_for_id(&world, 7), Some(main));
        assert_eq!(
            namespaced(RUNTIME_IDS_START + 3, 2),
            RUNTIME_IDS_START + 3,
            "not authored"
        );
    }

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
