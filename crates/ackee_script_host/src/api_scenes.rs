//! ABI 1.29 engine functions (Phase 43): additive scenes and scene changes with a loading
//! screen.
//!
//! What they ask for is world state the engine acts on at the end of the frame: the
//! [`AddedScenes`] it spawns and despawns, and the scene change it preloads and then loads.

use std::ffi::{c_char, c_void};

use ackee_scene::{AddedScenes, EngineRequests, SceneChange};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;

/// Whether this machine decides which scenes are in the world: not a networked client, whose
/// scenes are the server's (`ackee_engine::netplay`).
fn decides(world: &ackee_ecs::World) -> bool {
    world
        .resource::<ackee_net::NetRole>()
        .is_none_or(|role| role.has_authority())
}

pub(crate) unsafe extern "C" fn scene_add(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }).filter(|p| !p.is_empty()) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn scene_remove(host: *mut c_void, handle: u32) -> bool {
    with_host(host, false, |_, world| {
        decides(world)
            && world
                .resource_mut::<AddedScenes>()
                .is_some_and(|added| added.remove(handle))
    })
}

pub(crate) unsafe extern "C" fn scene_added_state(host: *mut c_void, handle: u32) -> u32 {
    with_host(host, ACKEE_SCENE_NONE, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn scene_change(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }).filter(|p| !p.is_empty()) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        let asked = world
            .resource::<EngineRequests>()
            .is_some_and(|r| r.change_scene.is_some());
        if asked || !decides(world) || world.resource::<SceneChange>().is_some() {
            return ACKEE_ERROR;
        }
        crate::api_gameplay::requests(world).change_scene = Some(path.to_owned());
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn scene_change_progress(host: *mut c_void) -> f32 {
    with_host(host, -1.0, |_, world| {
        // Asked for this frame and not yet started: at its very beginning.
        let asked = world
            .resource::<EngineRequests>()
            .is_some_and(|r| r.change_scene.is_some());
        match world.resource::<SceneChange>() {
            Some(change) => change.progress,
            None if asked => 0.0,
            None => -1.0,
        }
    })
}
