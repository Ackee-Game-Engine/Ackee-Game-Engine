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
//!
//! A tile's tree capsules are made again whenever one of its trees is felled (see
//! `terrain_trees`, which runs first).

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World, WorldView};
use ackee_physics::{
    BodyKind, CharacterController, Physics, RigidBody, TerrainSurface, TerrainTileShape,
    TreeCapsule,
};
use ackee_render::Camera;
use ackee_scene::hierarchy::{Hierarchy, world_transform};
use ackee_terrain::felled::{TerrainTrees, TreeId, trunk};
use ackee_terrain::foliage::place_tree;
use ackee_terrain::streaming::tile_distance;
use ackee_terrain::{
    DEFAULT_COLLIDER_RADIUS, StreamingSource, Terrain, TerrainLayout, TerrainStreamer, TileData,
    VERTEX_RESOLUTION,
};

use crate::terrain_streaming::TerrainStream;

/// How far around a dynamic body terrain gets colliders.
pub const BODY_COLLIDER_RADIUS: f32 = 4.0;
/// How much farther than its reach a source keeps a tile's collider.
pub const COLLIDER_HYSTERESIS: f32 = 16.0;

/// How much of its grip soaked ground loses: a tile at wetness 1 has half the friction it has
/// dry. Half rather than all of it because water on soil is slippery, not frictionless -- a
/// number that took a surface to zero would make a wet hillside a slide.
pub const WET_FRICTION_LOSS: f32 = 0.5;
/// A tile's friction is only written again when it has moved this far, so a drizzle does not
/// touch every collider in the world sixty times a second.
pub const FRICTION_STEP: f32 = 0.02;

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
pub fn streaming_sources(world: &mut (impl WorldView + Hierarchy)) -> Vec<Source> {
    // Which entities are sources, then where they are: composing a world transform reads
    // transforms of entities the queries never yielded, so it cannot run inside one.
    let mut wanted: Vec<(Entity, f32, bool)> = Vec::new();
    for (entity, source) in world.query::<(Entity, &StreamingSource)>() {
        wanted.push((entity, source.collider_radius, false));
    }
    for (entity, _) in world.query::<(Entity, &Camera)>() {
        wanted.push((entity, DEFAULT_COLLIDER_RADIUS, true));
    }
    for (entity, _) in world.query::<(Entity, &CharacterController)>() {
        wanted.push((entity, DEFAULT_COLLIDER_RADIUS, false));
    }
    for (entity, body) in world.query::<(Entity, &RigidBody)>() {
        if body.0.kind == BodyKind::Dynamic {
            wanted.push((entity, BODY_COLLIDER_RADIUS, false));
        }
    }
    wanted
        .into_iter()
        .filter_map(|(entity, collider_radius, view)| {
            let transform = world_transform(world, entity)?;
            Some(Source {
                position: transform.translation,
                collider_radius: collider_radius.max(0.0),
                view,
            })
        })
        .collect()
}

/// What [`update_terrain_colliders`] touches: the streaming sources and terrains it reads,
/// and the physics world it builds colliders in.
pub fn terrain_collider_access() -> ackee_ecs::SystemAccess {
    ackee_ecs::SystemAccess::new()
        .reads::<Terrain>()
        .reads::<TerrainStream>()
        .writes::<TerrainTrees>()
        .reads::<StreamingSource>()
        .reads::<Camera>()
        .reads::<CharacterController>()
        .reads::<RigidBody>()
        .reads::<ackee_scene::Transform>()
        .reads::<ackee_scene::Parent>()
        .reads::<ackee_net::Replicated>()
        .resource::<crate::surface::SurfaceGrid>()
        .resource::<ackee_core::FixedTime>()
        .resource::<ackee_net::NetRole>()
        .resource::<ackee_net::LocalClient>()
        .resource_mut::<Physics>()
}

/// The friction a terrain tile should be wearing: the dry friction of the layer with the most
/// weight at the tile's *centre*, lowered by the mean wetness of the grid over the tile.
///
/// The centre rather than a mean over the tile's splat, because friction is one number for a
/// height field of 65,536 cells however it is chosen, and the middle of the tile is the honest
/// answer to "what is this tile mostly made of". Wetness, on the other hand, is meant to vary
/// -- a tile half under a roof is half dry -- so that one is a mean, over a fixed four-by-four
/// pattern of samples.
fn tile_friction(
    terrain: &Terrain,
    layout: &ackee_terrain::TerrainLayout,
    stream: &ackee_terrain::TerrainStreamer,
    origin: Vec3,
    tile: (u32, u32),
    grid: Option<&crate::surface::SurfaceGrid>,
) -> f32 {
    let [centre_x, centre_z] = layout.tile_center(tile.0, tile.1);
    let query = ackee_terrain::TerrainQuery::new(*layout, stream);
    let dry = match query.layer_at(centre_x, centre_z) {
        Some(layer) => terrain.friction_of_layer(layer),
        None => terrain.friction,
    };
    let wetness = grid.map_or(0.0, |grid| {
        grid.mean_wetness_over(
            layout.tile_center_in(origin, tile.0, tile.1),
            layout.tile_size() / 2.0,
        )
    });
    dry * (1.0 - WET_FRICTION_LOSS * wetness.clamp(0.0, 1.0))
}

/// Adds and removes terrain tile colliders for the current streaming sources.
pub fn update_terrain_colliders(world: &mut (impl WorldView + Hierarchy)) {
    crate::terrain_trees::update_trees(world);
    if world.resource::<Physics>().is_none() {
        return;
    }
    let sources = streaming_sources(world);
    let streamed: Vec<Entity> = world
        .query::<(Entity, &Terrain, &TerrainStream)>()
        .map(|(entity, _, _)| entity)
        .collect();
    let terrains: Vec<(Entity, Vec3)> = streamed
        .into_iter()
        .filter_map(|entity| Some((entity, world_transform(world, entity)?.translation)))
        .collect();
    world.with_resource_mut::<Physics, _>(|physics, world| {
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
            let surface = surface_of(terrain);
            let trees = world.get::<TerrainTrees>(entity);
            for (x, z) in stream.loaded_tiles() {
                if current.contains(&(x, z)) || !reach(x, z, 0.0) {
                    continue;
                }
                let Some(tile) = stream.tile_data(x, z) else {
                    continue;
                };
                let shape = TerrainTileShape {
                    heights: tile.heights(),
                    resolution: VERTEX_RESOLUTION as usize,
                    holes: tile.hole_bits(),
                    size: layout.tile_size(),
                    height_scale: layout.height_scale,
                    // In `f64` for a far or a huge terrain (Phase 55b).
                    center: layout.tile_center_in(origin, x, z),
                };
                if let Err(error) = physics.insert_terrain_tile(entity, (x, z), &shape, &surface) {
                    ackee_core::log::warn!(%error, x, z, "cannot build a terrain tile collider");
                    continue;
                }
                if let Some(trees) = trees {
                    plant(
                        physics,
                        entity,
                        (x, z),
                        tile,
                        layout,
                        trees,
                        origin,
                        &surface,
                    );
                }
            }
            if let Some(trees) = trees {
                replant_tiles(physics, entity, stream, trees, origin, &surface);
            }

            // And the weather's share of it: every tile the terrain has, re-surfaced when the
            // wetness under it has moved far enough to be worth a write. This never rebuilds a
            // collider and never reads tile data, so `terrain_hash` is exactly what it was.
            let grid = world.resource::<crate::surface::SurfaceGrid>();
            for tile in physics.terrain_tiles(entity) {
                let wanted = tile_friction(terrain, layout, stream, origin, tile, grid);
                let current = physics.terrain_tile_friction(entity, tile);
                if current.is_none_or(|current| (current - wanted).abs() > FRICTION_STEP) {
                    physics.set_terrain_tile_friction(entity, tile, wanted);
                }
            }
        }
    });
}

fn surface_of(terrain: &Terrain) -> TerrainSurface {
    TerrainSurface {
        friction: terrain.friction,
        restitution: 0.0,
        layer: terrain.layer.clone(),
    }
}

/// Makes the tree colliders of every tile that lost a tree since they were made again: what
/// [`update_terrain_colliders`] does each step, for physics put back to an earlier one.
pub(crate) fn replant(world: &mut World) {
    world.resource_scope::<Physics, _>(|world, physics| {
        for (entity, terrain, stream, trees) in
            world.query_ref::<(Entity, &Terrain, &TerrainStream, &TerrainTrees)>()
        {
            if let Some(origin) = world_transform(world, entity).map(|t| t.translation) {
                replant_tiles(
                    physics,
                    entity,
                    &stream.0,
                    trees,
                    origin,
                    &surface_of(terrain),
                );
            }
        }
    });
}

fn replant_tiles(
    physics: &mut Physics,
    entity: Entity,
    stream: &TerrainStreamer,
    trees: &TerrainTrees,
    origin: Vec3,
    surface: &TerrainSurface,
) {
    if trees.is_untouched() {
        return;
    }
    for tile in physics.terrain_tiles(entity) {
        if physics.terrain_trees_revision(entity, tile) != trees.revision(tile)
            && let Some(data) = stream.tile_data(tile.0, tile.1)
        {
            plant(
                physics,
                entity,
                tile,
                data,
                stream.layout(),
                trees,
                origin,
                surface,
            );
        }
    }
}

/// Gives a tile the capsules of its trees that still stand, for tree layers with colliders.
#[allow(clippy::too_many_arguments)]
fn plant(
    physics: &mut Physics,
    entity: Entity,
    tile: (u32, u32),
    data: &TileData,
    layout: &TerrainLayout,
    trees: &TerrainTrees,
    origin: Vec3,
    surface: &TerrainSurface,
) {
    let mut capsules = Vec::new();
    for index in 0..trees.layer_count() {
        let Some(layer) = trees.layer(index).filter(|layer| layer.collider.is_some()) else {
            continue;
        };
        let (radius, height) = trunk(layer);
        for (i, tree) in data.trees().iter().enumerate() {
            let id = TreeId {
                tile,
                index: i as u32,
            };
            if usize::from(tree.layer) != index || trees.fall(id).is_some() {
                continue;
            }
            if let Some(placed) = place_tree(layout, data, tile, id.index, layer) {
                capsules.push(TreeCapsule {
                    base: origin + placed.position,
                    radius: radius * placed.scale,
                    height: height * placed.scale,
                });
            }
        }
    }
    if let Err(error) = physics.insert_terrain_trees(entity, tile, &capsules, surface) {
        let (x, z) = tile;
        ackee_core::log::warn!(%error, x, z, "cannot build a terrain tile's tree colliders");
    }
    physics.set_terrain_trees_revision(entity, tile, trees.revision(tile));
}
