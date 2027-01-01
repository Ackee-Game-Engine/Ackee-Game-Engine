//! Streaming at speed (ADR 0166): what is asked for ahead along the way each source travels.
//!
//! A radius about the camera is enough on foot. In a plane it is all used up by the time the disk
//! answers. With `[streaming] look_ahead` in `ackee.toml`, where each source will be in that many
//! seconds is asked for as well: grid cells, levels and terrain tiles. Only what is *loaded* follows
//! from it. What is in the world, and when it joins, is decided by where the sources are, as it
//! always was, so a replay does not depend on it.

use std::collections::BTreeMap;

use ackee_core::math::{DVec3, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::Camera;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::world_origin::WorldOrigin;
use ackee_terrain::StreamingSource;

/// The places asked for along a source's way, at most.
const MOST_STEPS: f32 = 12.0;
/// A source slower than this, in metres a second, is on foot: its radius serves it.
const SLOWEST: f32 = 8.0;
/// One that moved further than this in a frame was put there. It did not travel.
const TELEPORT: f64 = 250.0;
/// The seconds over which a source's velocity is smoothed.
const SMOOTHED: f32 = 0.25;

#[derive(Debug, Clone, Copy)]
struct Track {
    /// Absolute, so that a move of the world's origin is no travel.
    at: DVec3,
    velocity: Vec3,
}

/// How far ahead is streamed, and how each source travels. A world resource; without it, or with
/// none of its seconds, nothing is asked for ahead.
#[derive(Debug, Default)]
pub struct LookAhead {
    seconds: f32,
    tracks: BTreeMap<u64, Track>,
}

impl LookAhead {
    pub fn new(seconds: f32) -> Self {
        Self {
            seconds: match seconds.is_finite() {
                true => seconds.clamp(0.0, ackee_project::MAX_LOOK_AHEAD),
                false => 0.0,
            },
            tracks: BTreeMap::new(),
        }
    }

    /// The places a source comes to, as offsets from where it is, nearest first and at most
    /// `apart` metres from each other unless the way is long.
    pub fn places(&self, source: Entity, apart: f32) -> Vec<Vec3> {
        let Some(track) = self.tracks.get(&source.to_bits()) else {
            return Vec::new();
        };
        if track.velocity.length() < SLOWEST {
            return Vec::new();
        }
        let way = track.velocity * self.seconds;
        let steps = (way.length() / apart.max(1.0))
            .ceil()
            .clamp(1.0, MOST_STEPS);
        (1..=steps as u32)
            .map(|i| way * (i as f32 / steps))
            .collect()
    }
}

/// [`LookAhead::places`] of the world's, if it looks ahead.
pub(crate) fn places(world: &World, source: Entity, apart: f32) -> Vec<Vec3> {
    (world.resource::<LookAhead>()).map_or_else(Vec::new, |ahead| ahead.places(source, apart))
}

/// Notes how each source has travelled since the last frame. First in the frame's streaming.
pub fn update_look_ahead(world: &mut World) {
    if !(world.resource::<LookAhead>()).is_some_and(|ahead| ahead.seconds > 0.0) {
        return;
    }
    // The clock stands while the grid waits for a cell, and so do the sources.
    let dt = (world.resource::<ackee_core::Time>()).map_or(0.0, |time| time.delta_secs());
    if dt <= 0.0 {
        return;
    }
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let mut sources: Vec<Entity> = (world.query_ref::<(Entity, &StreamingSource)>())
        .map(|(entity, _)| entity)
        .chain((world.query_ref::<(Entity, &Camera)>()).map(|(entity, _)| entity))
        .collect();
    sources.sort_by_key(|e| e.to_bits());
    sources.dedup();
    let places: Vec<(u64, DVec3)> = (sources.into_iter())
        .filter_map(|e| {
            let at = world_transform(world, e)?.translation;
            Some((e.to_bits(), DVec3::from(origin.absolute(at))))
        })
        .collect();
    let ahead = world.resource_mut::<LookAhead>().expect("read above");
    let before = std::mem::take(&mut ahead.tracks);
    for (source, at) in places {
        let velocity = match before.get(&source) {
            Some(track) if track.at.distance(at) <= TELEPORT => {
                let now = ((at - track.at) / f64::from(dt)).as_vec3();
                track.velocity.lerp(now, (dt / SMOOTHED).min(1.0))
            }
            _ => Vec3::ZERO,
        };
        ahead.tracks.insert(source, Track { at, velocity });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::Transform;
    use std::time::Duration;

    fn flying(seconds: f32) -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(ackee_core::Time::default());
        world.insert_resource(WorldOrigin::default());
        world.insert_resource(LookAhead::new(seconds));
        let source = world.spawn_bundle((
            Transform::default(),
            StreamingSource {
                collider_radius: 1.0,
            },
        ));
        (world, source)
    }

    fn fly(world: &mut World, source: Entity, by: Vec3, frames: usize) {
        for _ in 0..frames {
            world
                .get_mut::<Transform>(source)
                .expect("there")
                .translation += by;
            (world.resource_mut::<ackee_core::Time>().expect("there"))
                .update_with_delta(Duration::from_millis(20));
            update_look_ahead(world);
        }
    }

    #[test]
    fn the_way_ahead_is_as_far_as_the_source_goes_in_the_time() {
        let (mut world, source) = flying(3.0);
        // 100 m/s along X.
        fly(&mut world, source, Vec3::X * 2.0, 200);
        let places = places(&world, source, 64.0);
        assert_eq!(places.len(), 5);
        assert!((places[4].x - 300.0).abs() < 2.0, "{places:?}");
        assert!(places.windows(2).all(|w| w[1].x - w[0].x <= 64.0));
    }

    #[test]
    fn a_teleport_a_moved_origin_and_a_walk_are_no_flight() {
        let (mut world, source) = flying(3.0);
        fly(&mut world, source, Vec3::X * 2.0, 200);
        let before = places(&world, source, 64.0);
        // The origin moves under it: the same way.
        world
            .get_mut::<Transform>(source)
            .expect("there")
            .translation -= Vec3::X * 400.0;
        world.resource_mut::<WorldOrigin>().expect("there").offset[0] += 400.0;
        fly(&mut world, source, Vec3::X * 2.0, 1);
        let after = places(&world, source, 64.0);
        assert!((after[4] - before[4]).length() < 1.0, "{after:?}");
        fly(&mut world, source, Vec3::Z * 5000.0, 1);
        assert!(places(&world, source, 64.0).is_empty(), "put there");
        fly(&mut world, source, Vec3::X * 0.08, 200);
        assert!(places(&world, source, 64.0).is_empty(), "on foot");
        // Off unless the project asks.
        let (mut world, source) = flying(0.0);
        fly(&mut world, source, Vec3::X * 2.0, 50);
        assert!(places(&world, source, 64.0).is_empty());
    }
}
