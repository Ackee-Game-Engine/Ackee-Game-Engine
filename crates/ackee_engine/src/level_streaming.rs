//! Streaming volumes (Phase 43c): sub-levels added and removed by where the player is.
//!
//! A volume is an entity with a [`StreamingVolumeDesc`] section: a box in its own frame and the
//! scenes it keeps in the world. Once a frame ([`update_level_streaming`], after the scripts,
//! before the preloads move along) each level is measured against the streaming sources --
//! the entities with a `streaming_source`, or, where there are none, the active camera:
//!
//! - a source within the volume's `margin` of the box (metres in the world, whatever the
//!   entity's scale) asks for the level's preload ([`AssetPreloads::request`]), so its models
//!   and textures decode on the I/O workers while the player walks up;
//! - a source inside the box adds the level ([`crate::added_scenes::add_scene`]) at the end of
//!   the frame. The add waits for the level's preload first, as a prefab spawn does (32b), so
//!   what the frame holds is the same whether the disk was fast or slow: a slow disk makes that
//!   one frame long, never a different frame;
//! - once no source is within the margin of any volume naming the level, it is removed.
//!
//! The volumes decide only by positions the simulation already has, so a replay streams the
//! same levels on the same frames. A level that is already added (one the scene lists as
//! loaded at start, or one gameplay added) when a volume first wants it is taken over rather
//! than added again; a level the volumes have added and gameplay removes is added again while
//! a source is still inside.

use std::collections::BTreeMap;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_render::Camera;
use ackee_scene::format::StreamingVolumeDesc;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::{AddedScenes, AssetPreloads, Transform};
use ackee_terrain::StreamingSource;

/// A streaming volume on an entity: the runtime side of [`StreamingVolumeDesc`].
#[derive(Debug, Clone, PartialEq)]
pub struct StreamingVolume {
    /// Box half-extents in metres, local.
    pub half_extents: Vec3,
    /// The scenes it keeps in the world, relative to the asset directory.
    pub levels: Vec<String>,
    /// Metres around the box in which its levels preload and stay.
    pub margin: f32,
}

impl Component for StreamingVolume {}

impl StreamingVolume {
    pub fn from_desc(desc: &StreamingVolumeDesc) -> Self {
        Self {
            half_extents: Vec3::from(desc.half_extents).abs(),
            levels: desc.levels.clone(),
            margin: desc.margin.max(0.0),
        }
    }
}

/// How near the sources are to a level's volumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// Further than every margin.
    Far,
    /// Within a margin: preloading, and kept if it is in.
    Near,
    /// Inside a box: in the world.
    Inside,
}

/// What the volumes have done with a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Streamed {
    /// Preload asked for; not in the world.
    Preloading,
    /// In the world as the added scene with this handle.
    Added(u32),
}

/// The levels the volumes hold, by path. A world resource.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelStreaming {
    pub levels: BTreeMap<String, Streamed>,
}

impl LevelStreaming {
    /// The levels the volumes have in the world, in path order.
    pub fn added(&self) -> impl Iterator<Item = &str> {
        self.levels
            .iter()
            .filter(|(_, s)| matches!(s, Streamed::Added(_)))
            .map(|(path, _)| path.as_str())
    }
}

/// Metres from `point` to the box of `half` in `transform`'s frame, measured in the world (0
/// inside).
pub fn distance_to_box(transform: &Transform, half: Vec3, point: Vec3) -> f32 {
    let scale = transform.scale.abs().max(Vec3::splat(1e-6));
    let local = (transform.rotation.inverse() * (point - transform.translation)) / scale;
    ((local.abs() - half).max(Vec3::ZERO) * scale).length()
}

/// Where the streaming sources are: the `streaming_source` entities, or the active camera
/// where there are none. In entity order.
pub fn sources(world: &World) -> Vec<Vec3> {
    (source_entities(world).into_iter())
        .map(|(_, at)| at)
        .collect()
}

/// [`sources`], each with its entity.
pub fn source_entities(world: &World) -> Vec<(Entity, Vec3)> {
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &StreamingSource)>()
        .map(|(e, _)| e)
        .collect();
    if entities.is_empty() {
        entities.extend(
            world
                .query_ref::<(Entity, &Camera)>()
                .filter(|(_, camera)| camera.active)
                .map(|(e, _)| e)
                .take(1),
        );
    }
    entities.sort_by_key(|e| e.to_bits());
    entities
        .into_iter()
        .filter_map(|e| world_transform(world, e).map(|t| (e, t.translation)))
        .collect()
}

/// How near the sources are to each level any volume names.
pub fn reaches(world: &World) -> BTreeMap<String, Reach> {
    let mut volumes: Vec<(Entity, StreamingVolume)> = world
        .query_ref::<(Entity, &StreamingVolume)>()
        .map(|(e, v)| (e, v.clone()))
        .collect();
    volumes.sort_by_key(|(e, _)| e.to_bits());
    let sources = sources(world);
    // A level the sources are about to come near is preloaded, as one they are near is.
    let ahead: Vec<Vec3> = (source_entities(world).into_iter())
        .flat_map(|(e, at)| {
            (crate::look_ahead::places(world, e, 64.0).into_iter()).map(move |by| at + by)
        })
        .collect();
    let mut reach = BTreeMap::new();
    for (entity, volume) in volumes {
        let Some(transform) = world_transform(world, entity) else {
            continue;
        };
        let nearest = sources
            .iter()
            .map(|&p| distance_to_box(&transform, volume.half_extents, p))
            .fold(f32::INFINITY, f32::min);
        let here = if nearest <= 0.0 {
            Reach::Inside
        } else if nearest <= volume.margin
            || (ahead.iter())
                .any(|&p| distance_to_box(&transform, volume.half_extents, p) <= volume.margin)
        {
            Reach::Near
        } else {
            Reach::Far
        };
        for level in &volume.levels {
            let entry = reach.entry(level.clone()).or_insert(Reach::Far);
            *entry = (*entry).max(here);
        }
    }
    reach
}

/// Adds, preloads and removes the volumes' levels by where the sources are. Runs in `Update`,
/// after the scripts and before the preloads move along.
pub fn update_level_streaming(world: &mut World) {
    // A networked client's levels are the server's to decide (`netplay::scenes`).
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
    {
        return;
    }
    let reach = reaches(world);
    if reach.is_empty()
        && world
            .resource::<LevelStreaming>()
            .is_none_or(|s| s.levels.is_empty())
    {
        return;
    }
    if world.resource::<LevelStreaming>().is_none() {
        world.insert_resource(LevelStreaming::default());
    }
    if world.resource::<AssetPreloads>().is_none() {
        world.insert_resource(AssetPreloads::default());
    }
    let held: Vec<String> = world
        .resource::<LevelStreaming>()
        .expect("inserted above")
        .levels
        .keys()
        .cloned()
        .collect();
    let mut levels: Vec<String> = reach.keys().cloned().collect();
    levels.extend(held.into_iter().filter(|l| !reach.contains_key(l)));
    for level in levels {
        let here = reach.get(&level).copied().unwrap_or(Reach::Far);
        let streamed = world
            .resource::<LevelStreaming>()
            .and_then(|s| s.levels.get(&level).copied());
        // A handle gameplay has removed since is no longer the volumes'.
        let streamed = match streamed {
            Some(Streamed::Added(handle)) if !is_added(world, handle) => Some(Streamed::Preloading),
            other => other,
        };
        let next = match (here, streamed) {
            (Reach::Inside, Some(Streamed::Added(handle))) => Some(Streamed::Added(handle)),
            (Reach::Inside, _) => {
                request_preload(world, &level);
                let handle =
                    adopt(world, &level).or_else(|| crate::added_scenes::add_scene(world, &level));
                match handle {
                    Some(handle) => {
                        ackee_core::log::info!(%level, handle, "level streamed in");
                        Some(Streamed::Added(handle))
                    }
                    None => {
                        ackee_core::log::warn!(%level, "no namespace is free for the level");
                        Some(Streamed::Preloading)
                    }
                }
            }
            (Reach::Near, None) => {
                request_preload(world, &level);
                Some(Streamed::Preloading)
            }
            (Reach::Near, kept) => kept,
            (Reach::Far, Some(Streamed::Added(handle))) => {
                crate::added_scenes::remove_scene(world, handle);
                ackee_core::log::info!(%level, handle, "level streamed out");
                None
            }
            (Reach::Far, _) => None,
        };
        let state = world
            .resource_mut::<LevelStreaming>()
            .expect("inserted above");
        match next {
            Some(next) => {
                state.levels.insert(level, next);
            }
            None => {
                state.levels.remove(&level);
            }
        }
    }
}

fn request_preload(world: &mut World, level: &str) {
    if let Some(preloads) = world.resource_mut::<AssetPreloads>() {
        preloads.request(level);
    }
}

/// Whether the added scene with this handle is (or is about to be) in the world.
fn is_added(world: &World, handle: u32) -> bool {
    world
        .resource::<AddedScenes>()
        .is_some_and(|added| added.scenes.iter().any(|s| s.handle == handle))
}

/// The handle of the level where something else has added it already.
fn adopt(world: &World, level: &str) -> Option<u32> {
    let wanted = ackee_scene::preload::preload_key(level);
    world
        .resource::<AddedScenes>()?
        .scenes
        .iter()
        .find(|s| ackee_scene::preload::preload_key(&s.path) == wanted)
        .map(|s| s.handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::Quat;

    #[test]
    fn the_distance_to_a_turned_scaled_box_is_in_world_metres() {
        let transform = Transform {
            translation: Vec3::new(10.0, 0.0, 0.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(2.0, 1.0, 1.0),
        };
        let half = Vec3::splat(1.0);
        assert_eq!(
            distance_to_box(&transform, half, Vec3::new(10.0, 0.0, 0.0)),
            0.0
        );
        // Turned a quarter, the box's local x (2 m half-width) runs along the world's -z.
        assert_eq!(
            distance_to_box(&transform, half, Vec3::new(10.0, 0.0, 1.9)),
            0.0
        );
        assert!((distance_to_box(&transform, half, Vec3::new(10.0, 0.0, 5.0)) - 3.0).abs() < 1e-5);
        assert!((distance_to_box(&transform, half, Vec3::new(14.0, 0.0, 0.0)) - 3.0).abs() < 1e-5);
    }
}
