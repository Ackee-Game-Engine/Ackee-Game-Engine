//! Terrain streaming in a game: each scene terrain's [`TerrainStream`] loads tiles around the
//! streaming sources every frame, and the renderer receives them a few at a time.
//!
//! - Around cameras, tiles load within the terrain's `load_radius`, so what the camera sees
//!   streams in ahead of it.
//! - Around every source (cameras, character controllers, dynamic bodies and
//!   `StreamingSource` entities), the tiles its colliders need load before physics runs, so
//!   the ground under a character is always there.
//! - At most [`MAX_TILE_UPLOADS_PER_FRAME`] tiles go to the GPU per frame, nearest a view
//!   first; evicted tiles leave the GPU.
//!
//! A headless server has no cameras, so it only loads what its players' colliders need.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{Renderer, TerrainRenderer};
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::streaming::tile_distance;
use ackee_terrain::{StreamingRequest, Terrain, TerrainStreamer};

use crate::terrain_physics::{COLLIDER_HYSTERESIS, streaming_sources};

/// Tiles uploaded to the GPU per frame, at most.
pub const MAX_TILE_UPLOADS_PER_FRAME: usize = 2;

pub use ackee_terrain::TerrainStream;

/// The hash of the ground this world stands on: the terrain half of the network handshake
/// ([`crate::netplay::start_server`] and [`start_client`](crate::netplay::start_client) pass
/// it, and a client whose hash differs is refused).
///
/// Every [`Terrain`] entity contributes the content hash of its manifest — which covers the
/// tile grid, the layers and every tile's heights, splat, holes, density and trees — together
/// with the fields that decide where that data ends up in the world (`world_size`,
/// `height_scale`) and how it collides (`layer`, `friction`). Left out are:
///
/// - the asset path, which is absolute and so differs between installs while the terrain it
///   names is the same;
/// - `load_radius` and `tile_budget`, which only say how much a machine keeps in memory, so a
///   client may stream more or less than the server.
///
/// A terrain whose manifest did not load contributes its fields alone, which no loaded
/// terrain can equal. Terrains fold in sorted order, so the hash does not depend on the order
/// the entities come in, and a world without terrain hashes to 0.
pub fn terrain_hash(world: &World) -> u64 {
    let mut terrains: Vec<u64> = world
        .query_ref::<(Entity, &Terrain)>()
        .map(|(entity, terrain)| {
            let mut bytes = Vec::with_capacity(32);
            bytes.extend_from_slice(&terrain.world_size.to_le_bytes());
            bytes.extend_from_slice(&terrain.height_scale.to_le_bytes());
            bytes.extend_from_slice(&terrain.friction.to_le_bytes());
            bytes.extend_from_slice(terrain.layer.as_bytes());
            bytes.push(0);
            match world.get::<TerrainStream>(entity) {
                Some(stream) => {
                    bytes.push(1);
                    bytes.extend_from_slice(&stream.0.manifest().content_hash().to_le_bytes());
                }
                None => bytes.push(0),
            }
            ackee_vfs::content_hash(&bytes)
        })
        .collect();
    if terrains.is_empty() {
        return 0;
    }
    terrains.sort_unstable();
    let bytes: Vec<u8> = terrains
        .iter()
        .flat_map(|hash| hash.to_le_bytes())
        .collect();
    ackee_vfs::content_hash(&bytes)
}

/// Streams every terrain for this frame's sources (see the module docs).
pub fn stream_terrain(world: &mut World) {
    stream_terrain_with_views(world, &[]);
}

/// [`stream_terrain`] with extra view positions that stream like cameras (the editor's scene
/// camera, which isn't an entity).
pub fn stream_terrain_with_views(world: &mut World, views: &[Vec3]) {
    let terrains: Vec<(Entity, Vec3, f32)> = world
        .query_ref::<(Entity, &Terrain, &TerrainStream)>()
        .filter_map(|(entity, terrain, _)| {
            Some((
                entity,
                world_transform(world, entity)?.translation,
                terrain.load_radius,
            ))
        })
        .collect();
    if terrains.is_empty() {
        return;
    }
    let sources = streaming_sources(world);
    let mut view_positions: Vec<Vec3> = views.to_vec();
    view_positions.extend(sources.iter().filter(|s| s.view).map(|s| s.position));
    for (entity, origin, load_radius) in terrains {
        let requests: Vec<StreamingRequest> = sources
            .iter()
            .map(|source| {
                let required = source.collider_radius + COLLIDER_HYSTERESIS;
                StreamingRequest {
                    position: source.position - origin,
                    reach: if source.view {
                        load_radius.max(required)
                    } else {
                        required
                    },
                    required,
                }
            })
            .chain(views.iter().map(|&view| StreamingRequest {
                position: view - origin,
                reach: load_radius,
                required: 0.0,
            }))
            .collect();
        let Some(stream) = world.get_mut::<TerrainStream>(entity) else {
            continue;
        };
        // Where the cameras are about to be, at a distance behind what is there now.
        let side = stream.0.layout().tile_size();
        let ahead: Vec<(StreamingRequest, f32)> = (sources.iter().zip(&requests))
            .filter(|(source, _)| source.view)
            .flat_map(|(source, here)| {
                (crate::look_ahead::places(world, source.entity, side).into_iter()).map(|by| {
                    let there = StreamingRequest {
                        position: here.position + by,
                        reach: load_radius,
                        required: 0.0,
                    };
                    (there, by.length())
                })
            })
            .collect();
        let Some(stream) = world.get_mut::<TerrainStream>(entity) else {
            continue;
        };
        let update = stream.0.update_ahead(&requests, &ahead);
        let renderer = world.get::<TerrainRenderer>(entity).copied();
        if let Some(renderer) = renderer
            && !ackee_render::is_headless(world)
        {
            let local_views: Vec<Vec3> = view_positions.iter().map(|v| *v - origin).collect();
            world.resource_scope::<Renderer, _>(|world, gpu| {
                let Some(stream) = world.get::<TerrainStream>(entity) else {
                    return;
                };
                upload_tiles(gpu, renderer, &stream.0, &update.evicted, &local_views);
            });
        }
    }
}

/// Removes evicted tiles from the GPU and uploads up to [`MAX_TILE_UPLOADS_PER_FRAME`] loaded
/// tiles it doesn't have, nearest a view first.
fn upload_tiles(
    renderer: &mut Renderer,
    terrain: TerrainRenderer,
    stream: &TerrainStreamer,
    evicted: &[(u32, u32)],
    views: &[Vec3],
) {
    for &(x, z) in evicted {
        renderer.remove_terrain_tile(terrain.terrain, x, z);
    }
    let Some(gpu) = renderer.terrain(terrain.terrain) else {
        return;
    };
    let layout = stream.layout();
    let mut missing: Vec<(f32, (u32, u32))> = stream
        .loaded_tiles()
        .into_iter()
        .filter(|&(x, z)| !gpu.has_tile(x, z))
        .map(|(x, z)| {
            let distance = views
                .iter()
                .map(|&view| tile_distance(layout, x, z, view))
                .fold(f32::INFINITY, f32::min);
            (distance, (x, z))
        })
        .collect();
    missing.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, (x, z)) in missing.into_iter().take(MAX_TILE_UPLOADS_PER_FRAME) {
        let Some(tile) = stream.tile_data(x, z) else {
            continue;
        };
        if !renderer.upload_terrain_tile(terrain.terrain, x, z, tile) {
            ackee_core::log::warn!(
                x,
                z,
                "a streamed terrain tile doesn't fit on the GPU; lower the terrain's tile budget"
            );
            break;
        }
    }
}
