//! The changes a game made to the world's ground, in its saves (ABI 1.62, ADR 0162).
//!
//! A project that sets `[game] save_world_edits` has them written into every save slot and put
//! back when it loads: the terrain's changed tiles, its tunnels and its water. One that does not
//! makes its changes again itself, and its saves are as they were.

use ackee_ecs::{Entity, World};
use ackee_scene::world_edits::{TerrainEditsDesc, WorldEditsDesc, from_base64, to_base64};
use ackee_scene::{EntityMap, SceneId};
use ackee_script_host::WorldBounds;
use ackee_terrain::TerrainStream;

/// What a save keeps of them, where the project asks for it and there are any.
pub(crate) fn capture(world: &World) -> Option<Box<WorldEditsDesc>> {
    if !crate::game::saves_world_edits(world) {
        return None;
    }
    ackee_core::profile_scope!("save world edits");
    let id = |entity: Entity| world.get::<SceneId>(entity).map(|id| id.0);
    let mut terrains: Vec<TerrainEditsDesc> = world
        .query_ref::<(Entity, &TerrainStream)>()
        .filter_map(|(entity, stream)| {
            let tiles: Vec<_> = (stream.0.patches().into_iter())
                .map(|((x, z), patch)| (x, z, to_base64(&patch)))
                .collect();
            (!tiles.is_empty()).then_some(TerrainEditsDesc {
                terrain: id(entity)?,
                tiles,
            })
        })
        .collect();
    terrains.sort_by_key(|terrain| terrain.terrain);
    let (roads, junctions) = ackee_script_host::save_roads(world);
    let edits = WorldEditsDesc {
        terrains,
        roads,
        junctions,
        networks: ackee_script_host::save_road_networks(world),
        bounds: (world.resource::<WorldBounds>()).map(|bounds| (bounds.min, bounds.max)),
        tunnels: ackee_script_host::save_tunnels(world, id),
        placed_water: ackee_script_host::save_placed_water(world, id),
        poured_water: ackee_script_host::save_poured_water(world, id),
    };
    (!edits.is_empty()).then(|| Box::new(edits))
}

/// Puts them back, once the scene's entities are there and before anything asks where the
/// ground is, and answers the roads and the junctions in the save's order. What cannot be is
/// left out, with its reason in the log.
pub(crate) fn restore(world: &mut World, edits: &WorldEditsDesc) -> [Vec<Option<Entity>>; 2] {
    ackee_core::profile_scope!("load world edits");
    let find = |world: &World, id: u64| {
        world
            .resource::<EntityMap>()
            .and_then(|map| map.entity(world, id))
    };
    for saved in &edits.terrains {
        let stream =
            find(world, saved.terrain).and_then(|terrain| world.get_mut::<TerrainStream>(terrain));
        let Some(stream) = stream else {
            ackee_core::log::error!(id = saved.terrain, "a save changes a terrain that is gone");
            continue;
        };
        for (x, z, patch) in &saved.tiles {
            let put = from_base64(patch)
                .ok_or_else(|| "it is not base64".to_string())
                .and_then(|patch| stream.0.apply_patch(*x, *z, &patch));
            if let Err(error) = put {
                ackee_core::log::error!(%error, x, z, "cannot put a saved change to the ground back");
            }
        }
    }
    for saved in &edits.tunnels {
        let built = find(world, saved.terrain)
            .and_then(|terrain| ackee_script_host::load_tunnel(world, terrain, saved));
        if built.is_none() {
            ackee_core::log::error!("cannot build a saved tunnel again");
        }
    }
    let mut roads = Vec::new();
    for saved in &edits.roads {
        roads.push(ackee_script_host::load_road(world, saved));
        if roads.last() == Some(&None) {
            ackee_core::log::error!("cannot build a saved road again");
        }
    }
    for saved in &edits.networks {
        if ackee_script_host::load_saved_network(world, saved).is_none() {
            ackee_core::log::error!(file = %saved.file, "cannot lay a saved road network again");
        }
    }
    let mut junctions = Vec::new();
    for saved in &edits.junctions {
        junctions.push(ackee_script_host::load_junction(world, saved));
        if junctions.last() == Some(&None) {
            ackee_core::log::error!("cannot build a saved junction again");
        }
    }
    if let Some((min, max)) = edits.bounds {
        world.insert_resource(WorldBounds { min, max });
    }
    // The seas first: poured water runs off into them.
    for saved in &edits.placed_water {
        let put = find(world, saved.water)
            .is_some_and(|water| ackee_script_host::load_placed_water(world, water, saved));
        if !put {
            ackee_core::log::error!(id = saved.water, "a save changes water that is gone");
        }
    }
    for saved in &edits.poured_water {
        let poured = find(world, saved.terrain)
            .and_then(|terrain| ackee_script_host::load_poured_water(world, terrain, saved));
        if poured.is_none() {
            ackee_core::log::error!("cannot pour saved water again");
        }
    }
    [roads, junctions]
}

/// Takes the roads, the tunnels and the poured water of a scene that is going with it, and what
/// was laid over it.
pub(crate) fn clear(world: &mut World) {
    world.remove_resource::<WorldBounds>();
    world.remove_resource::<ackee_script_host::Overlays>();
    ackee_script_host::clear_road_networks(world);
    ackee_script_host::clear_lanes(world);
    ackee_script_host::clear_gates(world);
    ackee_script_host::clear_roads(world);
    ackee_script_host::clear_tunnels(world);
    ackee_script_host::clear_poured_water(world);
}
