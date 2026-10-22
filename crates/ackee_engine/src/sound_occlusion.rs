//! Walls between the listener and a sound (Phase 40b).
//!
//! Every fixed tick, for each positional sound the audio record still has, in handle order:
//!
//! - **Rooms first.** Where the scene has rooms and portals (ADR 0064) and the sound is in
//!   another room from the listener, it is heard through the open portals by the shortest way
//!   ([`RoomGraph::sound_route`]): from the first portal on it, as far away as the way is long,
//!   and occluded only by what stands between the listener and that portal. A sound every way
//!   to which is shut is heard through the walls, fully occluded.
//! - **Then a ray** from the listener to the sound (or to the portal), against the collision
//!   layer `[audio.occlusion] layer` names. A hit makes the sound's target occlusion 1.
//!
//! Each sound's occlusion moves towards its target by a tick's share of `seconds`, so a door
//! closing on a sound takes it down smoothly and on the same tick on every machine. A sound
//! starts where its first ray puts it: a footstep behind a wall is muffled from its first
//! sample rather than easing into it after it has ended. The work is exclusive and walks the
//! sounds in order, so the result does not depend on how many threads the pool has; like the
//! rest of audio, it stays off the parallel tick.
//!
//! Each change of a sound's target is a report line, `occlusion <handle> <target> frame <n>`
//! (a sound heard in the clear from its start writes none), so what the walls did is part of
//! what a replay compares.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_ecs::World;
use ackee_physics::{LayerMask, Physics};
use ackee_render::rooms::{RoomGraph, SoundRoute};

use crate::audio::{Audio, OcclusionSettings, Route, SoundHandle};

/// How a project occludes sounds: `[audio.occlusion]`.
#[derive(Debug, Clone, PartialEq)]
pub struct OcclusionConfig {
    /// The collision layer walls are on; `None` tests no rays (rooms still route).
    pub layer: Option<String>,
    /// Seconds a sound takes to go from heard to fully occluded.
    pub seconds: f32,
}

impl Default for OcclusionConfig {
    fn default() -> Self {
        Self {
            layer: None,
            seconds: 0.25,
        }
    }
}

/// Each positional sound's occlusion now, and where it is heading, by handle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundOcclusion {
    pub amounts: BTreeMap<SoundHandle, f32>,
    pub targets: BTreeMap<SoundHandle, f32>,
}

/// Sets up occlusion from a project's `[audio.occlusion]`.
pub fn configure(world: &mut World, section: Option<&ackee_project::AudioOcclusionSection>) {
    let Some(section) = section else {
        world.insert_resource(OcclusionConfig::default());
        return;
    };
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_occlusion_settings(OcclusionSettings {
            attenuation_db: section.attenuation_db,
            low_pass: section.low_pass,
        });
    }
    world.insert_resource(OcclusionConfig {
        layer: Some(section.layer.clone()),
        seconds: section.seconds,
    });
}

/// How far from a wall a ray stops short, so a sound on a wall's surface is not behind it.
const SURFACE: f32 = 0.05;

/// The fixed-tick system: see the module.
pub fn update_sound_occlusion(world: &mut World) {
    if world.resource::<Audio>().is_none() {
        return;
    }
    crate::audio::stamp_frame(world);
    let Some(audio) = world.resource::<Audio>() else {
        return;
    };
    let handles: Vec<SoundHandle> = audio.spatial_handles().collect();
    if handles.is_empty() {
        if let Some(state) = world.resource_mut::<SoundOcclusion>() {
            state.amounts.clear();
            state.targets.clear();
        }
        return;
    }
    let listener = audio.listener().position;
    let config = world
        .resource::<OcclusionConfig>()
        .cloned()
        .unwrap_or_default();
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    let rooms = RoomGraph::from_world_at(world, 1.0);
    let physics = world.resource::<Physics>();
    let mask = config.layer.as_deref().and_then(|layer| {
        let index = physics?.collision_layers().index(layer)?;
        Some(LayerMask(1 << index))
    });
    let blocked = |to: ackee_core::math::Vec3| -> bool {
        let (Some(physics), Some(mask)) = (physics, mask) else {
            return false;
        };
        let offset = to - listener;
        let distance = offset.length();
        if distance <= SURFACE {
            return false;
        }
        physics
            .raycast_layers(listener, offset, distance - SURFACE, None, mask)
            .is_some()
    };
    let audio = world.resource::<Audio>().expect("checked above");
    let mut targets: Vec<(SoundHandle, f32, Option<Route>)> = Vec::with_capacity(handles.len());
    for handle in handles {
        let Some(sound) = audio.spatial_sound(handle) else {
            continue;
        };
        let route = rooms.as_ref().map_or(SoundRoute::Direct, |graph| {
            graph.sound_route(listener, sound.position)
        });
        let (target, route) = match route {
            SoundRoute::Direct => (f32::from(u8::from(blocked(sound.position))), None),
            SoundRoute::Through { portal, length } => (
                f32::from(u8::from(blocked(portal))),
                Some(Route {
                    via: portal,
                    length,
                }),
            ),
            SoundRoute::Shut => (1.0, None),
        };
        targets.push((handle, target, route));
    }
    if world.resource::<SoundOcclusion>().is_none() {
        world.insert_resource(SoundOcclusion::default());
    }
    let rate = if config.seconds > 0.0 {
        step / config.seconds
    } else {
        1.0
    };
    let state = world
        .resource_mut::<SoundOcclusion>()
        .expect("inserted above");
    let mut amounts = std::mem::take(&mut state.amounts);
    let mut heading = std::mem::take(&mut state.targets);
    amounts.retain(|handle, _| targets.iter().any(|(h, ..)| h == handle));
    heading.retain(|handle, _| targets.iter().any(|(h, ..)| h == handle));
    let audio = world.resource_mut::<Audio>().expect("checked above");
    for (handle, target, route) in targets {
        // A sound new this tick starts at its target.
        let now = amounts.entry(handle).or_insert(target);
        *now = if (target - *now).abs() <= rate {
            target
        } else {
            *now + rate * (target - *now).signum()
        };
        audio.set_occlusion(handle, *now, route);
        // A sound starts heading for 0, so only a wall in its way from the first tick on, or
        // a change after that, is a line.
        if heading.get(&handle).copied().unwrap_or(0.0) != target {
            audio.note_occlusion(handle, target);
        }
        heading.insert(handle, target);
    }
    let state = world
        .resource_mut::<SoundOcclusion>()
        .expect("inserted above");
    state.amounts = amounts;
    state.targets = heading;
}
