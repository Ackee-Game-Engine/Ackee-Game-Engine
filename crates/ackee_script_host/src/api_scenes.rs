//! ABI 1.29 engine functions (Phase 43): additive scenes and scene changes with a loading
//! screen.
//!
//! What they ask for is world state the engine acts on at the end of the frame: the
//! [`AddedScenes`] it spawns and despawns, and the scene change it preloads and then loads.

use crate::api::HostState;
use ackee_ecs::World;

use ackee_scene::{AddedScenes, EngineRequests, SceneChange};
use ackee_script_api::*;

/// Whether this machine decides which scenes are in the world: not a networked client, whose
/// scenes are the server's (`ackee_engine::netplay`).
/// One that has asked to leave its server this frame decides again: it leaves before the scene it
/// asks for loads.
fn decides(world: &ackee_ecs::World) -> bool {
    leaving(world)
        || world
            .resource::<ackee_net::NetRole>()
            .is_none_or(|role| role.has_authority())
}

/// Whether gameplay asked to leave the session this frame (ABI 1.57).
pub(crate) fn leaving(world: &ackee_ecs::World) -> bool {
    world
        .resource::<ackee_net::NetRequest>()
        .is_some_and(ackee_net::NetRequest::leaves)
}

pub(crate) fn scene_add(_: &mut HostState, world: &mut World, path: &str) -> u32 {
    if path.is_empty() {
        return 0;
    }
    if !decides(world) {
        return 0;
    }
    if world.resource::<AddedScenes>().is_none() {
        world.insert_resource(AddedScenes::default());
    }
    world
        .resource_mut::<AddedScenes>()
        .expect("inserted above")
        .add(path)
        .unwrap_or(0)
}

pub(crate) fn scene_remove(_: &mut HostState, world: &mut World, handle: u32) -> bool {
    decides(world)
        && world
            .resource_mut::<AddedScenes>()
            .is_some_and(|added| added.remove(handle))
}

pub(crate) fn scene_added_state(_: &mut HostState, world: &mut World, handle: u32) -> u32 {
    let Some(scene) = world
        .resource::<AddedScenes>()
        .and_then(|added| added.scenes.iter().find(|s| s.handle == handle))
    else {
        return ACKEE_SCENE_NONE;
    };
    if scene.loaded {
        ACKEE_SCENE_LOADED
    } else {
        ACKEE_SCENE_PENDING
    }
}

pub(crate) fn scene_change(_: &mut HostState, world: &mut World, path: &str) -> AckeeStatus {
    if path.is_empty() {
        return ACKEE_ERROR;
    }
    let asked = world
        .resource::<EngineRequests>()
        .is_some_and(|r| r.change_scene.is_some());
    if asked || !decides(world) || world.resource::<SceneChange>().is_some() {
        return ACKEE_ERROR;
    }
    crate::api_gameplay::requests(world).change_scene = Some(path.to_owned());
    ACKEE_OK
}

pub(crate) fn scene_change_progress(_: &mut HostState, world: &mut World) -> f32 {
    // Asked for this frame and not yet started: at its very beginning.
    let asked = world
        .resource::<EngineRequests>()
        .is_some_and(|r| r.change_scene.is_some());
    match world.resource::<SceneChange>() {
        Some(change) => change.progress,
        None if asked => 0.0,
        None => -1.0,
    }
}
