//! Terrain colliders around streaming sources.
//!
//! Every fixed step, before physics, each streamed terrain gets height field colliders for the
//! loaded tiles that come within reach of a streaming source (horizontally), and loses those
//! left out of reach or evicted:
//! - entities with a [`StreamingSource`] reach its `collider_radius`;
//! - cameras and character controllers reach [`DEFAULT_COLLIDER_RADIUS`];
//! - dynamic bodies reach [`BODY_COLLIDER_RADIUS`], so a ball rolling away from the player
//!   still has ground under it.
//!
//! A tile loses its collider only once no source is within its reach plus
//! [`COLLIDER_HYSTERESIS`], so a source moving back and forth across the edge doesn't rebuild
//! it every step. Streaming loads every tile within that distance before physics runs (see
//! `terrain_streaming`). On a server there are no cameras: its players' character controllers
//! are the sources.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::{
    BodyKind, CharacterController, Physics, RigidBody, TerrainSurface, TerrainTileShape,
    TreeCapsule,
};
use ackee_render::Camera;
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::foliage::place_trees;
use ackee_terrain::streaming::tile_distance;
use ackee_terrain::{DEFAULT_COLLIDER_RADIUS, StreamingSource, Terrain, VERTEX_RESOLUTION};

use crate::terrain_foliage::TerrainFoliage;
use crate::terrain_streaming::TerrainStream;

/// How far around a dynamic body terrain gets colliders.
pub const BODY_COLLIDER_RADIUS: f32 = 4.0;
/// How much farther than its reach a source keeps a tile's collider.
pub const COLLIDER_HYSTERESIS: f32 = 16.0;

/// Somewhere terrain is needed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// World position.
    pub position: Vec3,
    /// How far around it tiles collide.
    pub collider_radius: f32,
    /// A camera: terrain streams in around it for drawing, too.
    pub view: bool,
}

/// Every streaming source in the world.
pub fn streaming_sources(world: &World) -> Vec<Source> {
    let mut sources = Vec::new();
    let mut add = |entity: Entity, collider_radius: f32, view: bool| {
        if let Some(transform) = world_transform(world, entity) {
            sources.push(Source {
                position: transform.translation,
                collider_radius: collider_radius.max(0.0),
                view,
            });
        }
    };
    for (entity, source) in world.query_ref::<(Entity, &StreamingSource)>() {
        add(entity, source.collider_radius, false);
    }
    for (entity, _) in world.query_ref::<(Entity, &Camera)>() {
        add(entity, DEFAULT_COLLIDER_RADIUS, true);
    }
    for (entity, _) in world.query_ref::<(Entity, &CharacterController)>() {
        add(entity, DEFAULT_COLLIDER_RADIUS, false);
    }
    for (entity, body) in world.query_ref::<(Entity, &RigidBody)>() {
        if body.0.kind == BodyKind::Dynamic {
            add(entity, BODY_COLLIDER_RADIUS, false);
        }
    }
    sources
}

/// Adds and removes terrain tile colliders for the current streaming sources.
pub fn update_terrain_colliders(world: &mut World) {
    if world.resource::<Physics>().is_none() {
        return;
    }
    let sources = streaming_sources(world);
    let terrains: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &Terrain, &TerrainStream)>()
        .filter_map(|(entity, _, _)| Some((entity, world_transform(world, entity)?.translation)))
        .collect();
    world.resource_scope::<Physics, _>(|world, physics| {
        // Terrains that lost their streamer (or their component) lose their colliders.
        for entity in physics.terrain_entities() {
            if !terrains.iter().any(|(e, _)| *e == entity) {
                physics.remove_terrain(entity);
            }
        }
        for &(entity, origin) in &terrains {
            ackee_core::profile_scope!("terrain colliders");
            let (Some(terrain), Some(stream)) = (
                world.get::<Terrain>(entity),
                world.get::<TerrainStream>(entity),
            ) else {
                continue;
            };
            let stream = &stream.0;
            let layout = stream.layout();
            let reach = |x: u32, z: u32, extra: f32| {
                sources.iter().any(|source| {
                    tile_distance(layout, x, z, source.position - origin)
                        <= source.collider_radius + extra
                })
            };
            let current = physics.terrain_tiles(entity);
            for &(x, z) in &current {
                if !stream.is_loaded(x, z) || !reach(x, z, COLLIDER_HYSTERESIS) {
                    physics.remove_terrain_tile(entity, (x, z));
                }
            }
            let surface = TerrainSurface {
                friction: terrain.friction,
                restitution: 0.0,
                layer: terrain.layer.clone(),
            };
            for (x, z) in stream.loaded_tiles() {
                if current.contains(&(x, z)) || !reach(x, z, 0.0) {
                    continue;
                }
                let Some(tile) = stream.tile_data(x, z) else {
                    continue;
                };
                let [center_x, center_z] = layout.tile_center(x, z);
                let shape = TerrainTileShape {
                    heights: tile.heights(),
                    resolution: VERTEX_RESOLUTION as usize,
                    holes: tile.hole_bits(),
                    size: layout.tile_size(),
                    height_scale: layout.height_scale,
                    center: origin + Vec3::new(center_x, 0.0, center_z),
                };
                if let Err(error) = physics.insert_terrain_tile(entity, (x, z), &shape, &surface) {
                    ackee_core::log::warn!(%error, x, z, "cannot build a terrain tile collider");
                    continue;
                }
                // The tile's trees, for tree layers with colliders.
                let Some(foliage) = world.get::<TerrainFoliage>(entity) else {
                    continue;
                };
                let mut capsules = Vec::new();
                let mut instances = Vec::new();
                for (index, layer) in foliage.trees.iter().enumerate() {
                    let Some((layer, collider)) = layer
                        .as_ref()
                        .and_then(|layer| Some((layer, layer.collider?)))
                    else {
                        continue;
                    };
                    instances.clear();
                    place_trees(layout, tile, (x, z), index, layer, &mut instances);
                    capsules.extend(instances.iter().map(|tree| TreeCapsule {
                        base: origin + tree.position,
                        radius: collider.radius * tree.scale,
                        height: collider.height * tree.scale,
                    }));
                }
                if let Err(error) = physics.insert_terrain_trees(entity, (x, z), &capsules, &surface)
                {
                    ackee_core::log::warn!(%error, x, z, "cannot build a terrain tile's tree colliders");
                }
            }
        }
    });
}
