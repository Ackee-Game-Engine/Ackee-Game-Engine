//! Additive scenes (Phase 43a): scenes added to the world beside the one it was loaded from,
//! and taken away again, entity for entity.
//!
//! [`add_scene`] gives a handle at once; at the end of the frame ([`apply`]) the scene's entities
//! are spawned with their ids in the scene's own namespace (`ackee_scene::ids`), so two scenes
//! can both have an entity 7 and every entity's id says which scene it came from.
//! [`remove_scene`] takes away exactly the entities in that namespace, at the end of a frame and
//! through the same cleanup any despawn goes through (Phase 30a). An added scene's globals join
//! the world's where it has none of that name; its environment is the main scene's business and
//! is not applied. Saves list the added scenes, and their entities come back with their ids, so a
//! loaded save has them again.

use std::path::Path;

use ackee_ecs::{Entity, World};
use ackee_scene::format::SceneFile;
use ackee_scene::ids::{SceneId, SpawningNamespace, namespace_of};
use ackee_scene::{AddedScenes, Globals, hierarchy};

use crate::game::{attach_entity_tree, despawn_entity, finish_entity_refs};

/// Adds the scene at `path` (relative to the asset directory): its handle, and its entities at
/// the end of the frame. `None` when the world already holds as many as it can.
pub fn add_scene(world: &mut World, path: &str) -> Option<u32> {
    if world.resource::<AddedScenes>().is_none() {
        world.insert_resource(AddedScenes::default());
    }
    world
        .resource_mut::<AddedScenes>()
        .expect("inserted above")
        .add(path)
}

/// Takes an added scene's entities away at the end of the frame. Whether it was there.
pub fn remove_scene(world: &mut World, handle: u32) -> bool {
    world
        .resource_mut::<AddedScenes>()
        .is_some_and(|added| added.remove(handle))
}

/// The live entities whose ids are in `namespace`.
pub fn entities_of(world: &World, namespace: u64) -> Vec<Entity> {
    world
        .query_ref::<(Entity, &SceneId)>()
        .filter(|(_, id)| namespace_of(id.0) == namespace)
        .map(|(e, _)| e)
        .collect()
}

/// Spawns `scene`'s entities with their ids in `namespace`, and the globals it names that the
/// world has not got.
pub fn spawn_added(
    world: &mut World,
    scene: &SceneFile,
    asset_root: &Path,
    namespace: u64,
) -> Result<Vec<Entity>, String> {
    let mut scene = scene
        .resolve_prefabs(asset_root)
        .map_err(|e| e.to_string())?;
    // The entities of data layers that are off stay back (Phase 77d).
    crate::data_layers::withhold(world, &mut scene, namespace);
    // A scene's positions are absolute; where the origin has moved (Phase 55c) they are put
    // relative to it, in f64 so a scene far out arrives where it belongs.
    if let Some(origin) = world
        .resource::<crate::world_origin::WorldOrigin>()
        .filter(|origin| origin.moved())
        .copied()
    {
        for desc in &mut scene.entities {
            let t = &mut desc.transform.translation;
            let local = origin.local([f64::from(t[0]), f64::from(t[1]), f64::from(t[2])]);
            *t = local.to_array();
        }
    }
    if world.resource::<Globals>().is_none() {
        world.insert_resource(Globals::default());
    }
    let globals = world.resource_mut::<Globals>().expect("inserted above");
    for (name, value) in &scene.globals {
        globals.0.entry(name.clone()).or_insert(*value);
    }
    world.insert_resource(SpawningNamespace { namespace, next: 0 });
    let entities = scene
        .entities
        .iter()
        .map(|desc| {
            let entity = world.spawn();
            attach_entity_tree(world, entity, desc, asset_root);
            entity
        })
        .collect();
    world.remove_resource::<SpawningNamespace>();
    finish_entity_refs(world);
    Ok(entities)
}

/// Despawns every entity in `namespace`, parents before their children are reached (a parent
/// takes its children with it), through the script host when there is one so gameplay's
/// `on_end_play` runs, and the engine's cleanup either way.
pub fn despawn_namespace(world: &mut World, namespace: u64) {
    let members = entities_of(world, namespace);
    // The tops of the scene's trees: entities whose parent is not in it.
    let roots: Vec<Entity> = members
        .iter()
        .copied()
        .filter(|&e| {
            hierarchy::parent(world, e).is_none_or(|p| {
                world
                    .get::<SceneId>(p)
                    .is_none_or(|id| namespace_of(id.0) != namespace)
            })
        })
        .collect();
    for entity in roots {
        if !world.is_alive(entity) {
            continue;
        }
        if world.resource::<ackee_script_host::ScriptHost>().is_some() {
            world.resource_scope::<ackee_script_host::ScriptHost, _>(|world, host| {
                host.despawn(world, entity);
            });
        } else {
            despawn_entity(world, entity);
        }
    }
}

/// End of frame: spawns the scenes added this frame and takes away the ones removed.
pub fn apply(world: &mut World, asset_root: &Path) {
    let Some(added) = world.resource_mut::<AddedScenes>() else {
        return;
    };
    let removing = std::mem::take(&mut added.removing);
    let pending: Vec<(u32, String, u64)> = added
        .pending()
        .map(|s| (s.handle, s.path.clone(), s.namespace))
        .collect();
    for scene in removing {
        despawn_namespace(world, scene.namespace);
        crate::data_layers::forget_namespace(world, scene.namespace);
        ackee_core::log::info!(path = %scene.path, handle = scene.handle, "scene removed");
    }
    for (handle, path, namespace) in pending {
        // A scene still preloading (a streamed level, Phase 43c) is waited for, as a prefab
        // spawn waits for its own: the frame holds the same whatever the disk did.
        crate::preload::wait_for(world, &path);
        // A grid cell (Phase 77c) was read on the I/O workers already, or lives in memory.
        let cell = crate::world_grid::cell_scene(world, &path);
        let file = asset_root.join(&path);
        let result = cell
            .map(Ok)
            .unwrap_or_else(|| SceneFile::load(&file).map_err(|e| e.to_string()))
            .and_then(|scene| spawn_added(world, &scene, asset_root, namespace));
        match result {
            Ok(entities) => {
                ackee_core::log::info!(%path, handle, entities = entities.len(), "scene added");
                if let Some(added) = world.resource_mut::<AddedScenes>()
                    && let Some(scene) = added.scenes.iter_mut().find(|s| s.handle == handle)
                {
                    scene.loaded = true;
                }
            }
            Err(error) => {
                ackee_core::log::error!(%error, %path, "the scene could not be added");
                if let Some(added) = world.resource_mut::<AddedScenes>() {
                    added.scenes.retain(|s| s.handle != handle);
                }
            }
        }
    }
}
