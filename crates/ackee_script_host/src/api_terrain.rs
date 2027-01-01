//! ABI 1.8 engine functions: the height, normal and dominant layer of the terrain under a
//! point.
//!
//! Queries read every entity with a `Terrain` and a `TerrainStream`: the terrain sits at its
//! entity's world translation, and only its loaded tiles answer (see
//! [`ackee_terrain::TerrainQuery`], which splits cells the way physics does, so heights match
//! the colliders).

use crate::api::HostState;
use ackee_abi_core::{OptOut, TextOut};

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;
use ackee_terrain::{Terrain, TerrainQuery, TerrainStream};

/// The ground under a world point.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainSample {
    /// The terrain entity.
    pub terrain: Entity,
    /// World height of the ground.
    pub height: f32,
    /// Upward unit normal.
    pub normal: Vec3,
    /// The splat layer with the most weight, and its name.
    pub layer: usize,
    pub layer_name: String,
}

/// The ground under world point (`x`, `z`), from the highest terrain with ground there.
pub fn terrain_sample(world: &World, x: f32, z: f32) -> Option<TerrainSample> {
    let mut best: Option<TerrainSample> = None;
    for (entity, terrain, stream) in world.query_ref::<(Entity, &Terrain, &TerrainStream)>() {
        let Some(transform) = world_transform(world, entity) else {
            continue;
        };
        let origin = transform.translation;
        let streamer = &stream.0;
        let query = TerrainQuery::new(terrain.layout(streamer.manifest()), streamer);
        // In `f64` for a terrain far from the origin (Phase 55b), as before otherwise.
        let (lx, lz) = ackee_terrain::local_xz(x, z, origin);
        let Some((height, normal)) = query.height_and_normal_at_local(lx, lz) else {
            continue;
        };
        let height = origin.y + height;
        if best.as_ref().is_some_and(|b| b.height >= height) {
            continue;
        }
        let layer = query.layer_at(lx as f32, lz as f32).unwrap_or(0);
        let layer_name = streamer
            .manifest()
            .layers
            .get(layer)
            .map_or_else(String::new, |l| l.name.clone());
        best = Some(TerrainSample {
            terrain: entity,
            height,
            normal,
            layer,
            layer_name,
        });
    }
    best
}

/// Whether (`x`, `z`) is over a hole in some terrain, and no terrain has ground there.
pub(crate) fn terrain_is_hole_at(_: &mut HostState, world: &mut World, x: f32, z: f32) -> bool {
    let hole =
        world
            .query_ref::<(Entity, &Terrain, &TerrainStream)>()
            .any(|(entity, terrain, stream)| {
                let Some(transform) = world_transform(world, entity) else {
                    return false;
                };
                let (lx, lz) = ackee_terrain::local_xz(x, z, transform.translation);
                TerrainQuery::new(terrain.layout(stream.0.manifest()), &stream.0)
                    .is_hole_at_local(lx, lz)
            });
    hole && terrain_sample(world, x, z).is_none()
}

pub(crate) fn terrain_height_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out: OptOut<'_, f32>,
) -> bool {
    let Some(sample) = terrain_sample(world, x, z) else {
        return false;
    };
    out.set(sample.height);
    true
}

pub(crate) fn terrain_normal_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let Some(sample) = terrain_sample(world, x, z) else {
        return false;
    };
    out.set(AckeeVec3 {
        x: sample.normal.x,
        y: sample.normal.y,
        z: sample.normal.z,
    });
    true
}

pub(crate) fn terrain_layer_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out_name: TextOut<'_>,
    out_name_length: OptOut<'_, usize>,
) -> i32 {
    let Some(sample) = terrain_sample(world, x, z) else {
        return -1;
    };
    let name = sample.layer_name.as_bytes();
    out_name.put_bytes(name);
    out_name_length.set(name.len());
    i32::try_from(sample.layer).unwrap_or(-1)
}
