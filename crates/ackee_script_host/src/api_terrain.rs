//! ABI 1.8 engine functions: the height, normal and dominant layer of the terrain under a
//! point.
//!
//! Queries read every entity with a `Terrain` and a `TerrainStream`: the terrain sits at its
//! entity's world translation, and only its loaded tiles answer (see
//! [`ackee_terrain::TerrainQuery`], which splits cells the way physics does, so heights match
//! the colliders).

use std::ffi::{c_char, c_void};

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;
use ackee_terrain::{Terrain, TerrainQuery, TerrainStream};

use crate::api::with_host;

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

pub(crate) unsafe extern "C" fn terrain_height_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out: *mut f32,
) -> bool {
    with_host(host, false, |_, world| {
        let Some(sample) = terrain_sample(world, x, z) else {
            return false;
        };
        if !out.is_null() {
            // SAFETY: the caller passes a writable float (checked for null above).
            unsafe { *out = sample.height };
        }
        true
    })
}

pub(crate) unsafe extern "C" fn terrain_normal_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out: *mut AckeeVec3,
) -> bool {
    with_host(host, false, |_, world| {
        let Some(sample) = terrain_sample(world, x, z) else {
            return false;
        };
        if !out.is_null() {
            // SAFETY: the caller passes a writable vector (checked for null above).
            unsafe {
                *out = AckeeVec3 {
                    x: sample.normal.x,
                    y: sample.normal.y,
                    z: sample.normal.z,
                }
            };
        }
        true
    })
}

pub(crate) unsafe extern "C" fn terrain_layer_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out_name: *mut c_char,
    capacity: usize,
    out_name_length: *mut usize,
) -> i32 {
    with_host(host, -1, |_, world| {
        let Some(sample) = terrain_sample(world, x, z) else {
            return -1;
        };
        let name = sample.layer_name.as_bytes();
        if !out_name.is_null() {
            let count = name.len().min(capacity);
            // SAFETY: the caller's buffer is writable for `capacity` bytes.
            unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), out_name.cast::<u8>(), count) };
        }
        if !out_name_length.is_null() {
            // SAFETY: the caller passes a writable length (checked for null above).
            unsafe { *out_name_length = name.len() };
        }
        i32::try_from(sample.layer).unwrap_or(-1)
    })
}
