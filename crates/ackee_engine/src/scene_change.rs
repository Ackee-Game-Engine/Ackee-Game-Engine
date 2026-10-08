//! Loading screens (Phase 43d): a scene change that keeps the scene before it running, and
//! drawing, while the next one loads.
//!
//! `scene_load` replaces the scene at the end of the frame it is asked for in, and that frame
//! takes as long as the new scene takes to read and decode. A **scene change**
//! ([`EngineRequests::change_scene`]) preloads the new scene on the I/O workers first (32b) and
//! leaves the old one in the world meanwhile: its scripts go on running every frame, so a
//! module can draw a loading screen over it (or over nothing, having hidden it), with the
//! progress [`progress`] gives. Once the preload is done the change becomes an ordinary
//! `scene_load` at the end of the next frame, whose spawn then finds everything decoded.
//!
//! The frames of the load are the frame the change is asked for in up to and including the
//! frame the scene is replaced at the end of: the old scene's scripts run in each of them, so a
//! screen they draw is up on every one. The progress never goes back: it is the preload's share
//! of decoded dependencies, held at its highest, and 1 on the frame of the swap. Whether the old
//! scene's world goes on moving meanwhile is the game's call (`time_set_paused`).
//!
//! In a fixed-step run (a replay) preloads finish at the end of each frame, so a change takes
//! two frames whatever the disk; in a wall-clock one it takes as long as the disk does.

use ackee_ecs::World;
use ackee_scene::{AssetPreloads, EngineRequests, PreloadState};

/// A scene change in progress. A world resource, there from the frame the change was asked for
/// in until the scene is replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneChange {
    /// The scene coming, relative to the asset directory.
    pub path: String,
    /// How far it got, 0 to 1; never less than on the frame before.
    pub progress: f32,
    /// Frames it has been loading for, counting this one.
    pub frames: u32,
    /// The scene is replaced at the end of this frame.
    pub swapping: bool,
}

/// The scene change in progress, if any: what a loading screen reads.
pub fn loading(world: &World) -> Option<&SceneChange> {
    world.resource::<SceneChange>()
}

/// How far the scene change in progress got, 0 to 1; `None` when there is none.
pub fn progress(world: &World) -> Option<f32> {
    loading(world).map(|change| change.progress)
}

/// Asks for a scene change at the end of this frame's scripts: what gameplay's `scene_change`
/// does.
pub fn change_scene(world: &mut World, path: &str) {
    if world.resource::<EngineRequests>().is_none() {
        world.insert_resource(EngineRequests::default());
    }
    world
        .resource_mut::<EngineRequests>()
        .expect("inserted above")
        .change_scene = Some(path.to_owned());
}

/// Starts the scene changes asked for, moves the one in progress along, and turns it into a
/// load once its preload is done. Runs in `Update`, after the scripts, before the preloads move
/// along.
pub fn update_scene_change(world: &mut World) {
    let asked = world
        .resource_mut::<EngineRequests>()
        .and_then(|requests| requests.change_scene.take());
    if let Some(path) = asked {
        match world.resource::<SceneChange>() {
            Some(change) => ackee_core::log::warn!(
                path = %path,
                loading = %change.path,
                "a scene change is already in progress; this one is ignored"
            ),
            None => {
                if world.resource::<AssetPreloads>().is_none() {
                    world.insert_resource(AssetPreloads::default());
                }
                world
                    .resource_mut::<AssetPreloads>()
                    .expect("inserted above")
                    .request(&path);
                ackee_core::log::info!(%path, "scene change started");
                world.insert_resource(SceneChange {
                    path,
                    progress: 0.0,
                    frames: 0,
                    swapping: false,
                });
            }
        }
    }
    let Some(change) = world.resource::<SceneChange>().cloned() else {
        return;
    };
    if change.swapping {
        // The load it became did not replace the scene (it failed, and the log says why).
        world.remove_resource::<SceneChange>();
        return;
    }
    let preloads = world.resource::<AssetPreloads>();
    let state = preloads.and_then(|p| p.state(&change.path));
    let progress = preloads
        .and_then(|p| p.progress(&change.path))
        .unwrap_or(0.0)
        .max(change.progress);
    // Done (or failed, which the load reports) by the end of the last frame: the scene is
    // replaced at the end of this one. A preload let go meanwhile counts as done.
    let swapping = !matches!(state, Some(PreloadState::Loading)) && change.frames > 0;
    if swapping {
        if world.resource::<EngineRequests>().is_none() {
            world.insert_resource(EngineRequests::default());
        }
        world
            .resource_mut::<EngineRequests>()
            .expect("inserted above")
            .load_scene = Some(change.path.clone());
    }
    world.insert_resource(SceneChange {
        progress: if swapping { 1.0 } else { progress },
        frames: change.frames + 1,
        swapping,
        ..change
    });
}
