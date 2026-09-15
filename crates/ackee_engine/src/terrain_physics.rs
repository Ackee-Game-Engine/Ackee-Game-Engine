//! Terrain colliders around streaming sources.
//!
//! Every fixed step, before physics, each loaded terrain gets height field colliders for the
//! tiles that come within reach of a streaming source (horizontally), and loses those left out
//! of reach:
//! - entities with a [`StreamingSource`] reach its `collider_radius`;
//! - cameras and character controllers reach [`DEFAULT_COLLIDER_RADIUS`];
//! - dynamic bodies reach [`BODY_COLLIDER_RADIUS`], so a ball rolling away from the player
//!   still has ground under it.
//!
//! A tile loses its collider only once no source is within its reach plus
//! [`COLLIDER_HYSTERESIS`], so a source moving back and forth across the edge doesn't rebuild
//! it every step. On a server there are no cameras: its players' character controllers are
//! the sources.

use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{
    BodyKind, CharacterController, Physics, RigidBody, TerrainSurface, TerrainTileShape,
};
use ackee_render::Camera;
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::{
    DEFAULT_COLLIDER_RADIUS, StreamingSource, Terrain, TerrainAsset, VERTEX_RESOLUTION,
};

/// How far around a dynamic body terrain gets colliders.
pub const BODY_COLLIDER_RADIUS: f32 = 4.0;
/// How much farther than its reach a source keeps a tile's collider.
pub const COLLIDER_HYSTERESIS: f32 = 16.0;

/// A terrain's tiles, loaded whole when it spawns (until streaming loads them in pieces).
#[derive(Debug, Clone)]
pub struct LoadedTerrain(pub Arc<TerrainAsset>);

impl Component for LoadedTerrain {}

/// Where terrain must be collidable: world positions and how far around them.
pub fn streaming_sources(world: &World) -> Vec<(Vec3, f32)> {
    let mut sources = Vec::new();
    let mut add = |entity: Entity, radius: f32| {
        if let Some(transform) = world_transform(world, entity) {
            sources.push((transform.translation, radius));
        }
    };
    for (entity, source) in world.query_ref::<(Entity, &StreamingSource)>() {
        add(entity, source.collider_radius);
    }
    for (entity, _) in world.query_ref::<(Entity, &Camera)>() {
        add(entity, DEFAULT_COLLIDER_RADIUS);
    }
    for (entity, _) in world.query_ref::<(Entity, &CharacterController)>() {
        add(entity, DEFAULT_COLLIDER_RADIUS);
    }
    for (entity, body) in world.query_ref::<(Entity, &RigidBody)>() {
        if body.0.kind == BodyKind::Dynamic {
            add(entity, BODY_COLLIDER_RADIUS);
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
    let terrains: Vec<(Entity, Vec3, Terrain, Arc<TerrainAsset>)> = world
        .query_ref::<(Entity, &Terrain, &LoadedTerrain)>()
        .filter_map(|(entity, terrain, loaded)| {
            let origin = world_transform(world, entity)?.translation;
            Some((entity, origin, terrain.clone(), loaded.0.clone()))
        })
        .collect();
    world.resource_scope::<Physics, _>(|_, physics| {
        // Terrains that lost their data (or their component) lose their colliders.
        for entity in physics.terrain_entities() {
            if !terrains.iter().any(|(e, ..)| *e == entity) {
                physics.remove_terrain(entity);
            }
        }
        for (entity, origin, terrain, asset) in &terrains {
            ackee_core::profile_scope!("terrain colliders");
            let (wanted, kept) = tiles_in_reach(terrain, asset, *origin, &sources);
            let layout = terrain.layout(&asset.manifest);
            let (width, _) = layout.tiles;
            let current = physics.terrain_tiles(*entity);
            for &(x, z) in &current {
                if !kept[(z * width + x) as usize] {
                    physics.remove_terrain_tile(*entity, (x, z));
                }
            }
            let surface = TerrainSurface {
                friction: terrain.friction,
                restitution: 0.0,
                layer: terrain.layer.clone(),
            };
            for (x, z) in asset.manifest.tile_coords() {
                if !wanted[(z * width + x) as usize] || current.contains(&(x, z)) {
                    continue;
                }
                let tile = asset.tile(x, z);
                let [center_x, center_z] = layout.tile_center(x, z);
                let shape = TerrainTileShape {
                    heights: tile.heights(),
                    resolution: VERTEX_RESOLUTION as usize,
                    holes: tile.hole_bits(),
                    size: layout.tile_size(),
                    height_scale: layout.height_scale,
                    center: *origin + Vec3::new(center_x, 0.0, center_z),
                };
                if let Err(error) = physics.insert_terrain_tile(*entity, (x, z), &shape, &surface) {
                    ackee_core::log::warn!(%error, x, z, "cannot build a terrain tile collider");
                }
            }
        }
    });
}

/// For every tile, row by row: whether a source reaches it, and whether one is close enough
/// to keep an existing collider.
fn tiles_in_reach(
    terrain: &Terrain,
    asset: &TerrainAsset,
    origin: Vec3,
    sources: &[(Vec3, f32)],
) -> (Vec<bool>, Vec<bool>) {
    let layout = terrain.layout(&asset.manifest);
    let (width, depth) = layout.tiles;
    let count = (width * depth) as usize;
    let (mut wanted, mut kept) = (vec![false; count], vec![false; count]);
    let size = layout.tile_size();
    let [min_x, min_z] = layout.tile_min(0, 0);
    for &(position, radius) in sources {
        let local = position - origin;
        let reach = radius.max(0.0) + COLLIDER_HYSTERESIS;
        // Only the tiles under the source's reach, not every tile.
        let range = |at: f32, min: f32, tiles: u32| {
            let first = ((at - reach - min) / size).floor().max(0.0) as u32;
            let last = ((at + reach - min) / size).floor();
            (last >= 0.0 && first < tiles).then(|| first..=(last as u32).min(tiles - 1))
        };
        let (Some(columns), Some(rows)) =
            (range(local.x, min_x, width), range(local.z, min_z, depth))
        else {
            continue;
        };
        for z in rows {
            for x in columns.clone() {
                let [tile_x, tile_z] = layout.tile_min(x, z);
                let dx = (tile_x - local.x).max(local.x - (tile_x + size)).max(0.0);
                let dz = (tile_z - local.z).max(local.z - (tile_z + size)).max(0.0);
                let distance = (dx * dx + dz * dz).sqrt();
                let index = (z * width + x) as usize;
                wanted[index] |= distance <= radius;
                kept[index] |= distance <= reach;
            }
        }
    }
    (wanted, kept)
}
