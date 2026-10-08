//! Additive scenes and scene changes with a loading screen (ABI 1.29, Phase 43).
//!
//! [`Context::add_scene`] puts a scene's entities in the world beside the one playing, their
//! ids in a namespace of the scene's own, and [`Context::remove_scene`] takes exactly them away
//! again. [`Context::change_scene`] replaces the scene once the next one has preloaded, the
//! scene playing now running on meanwhile: draw a loading screen from it with
//! [`Context::scene_change_progress`].
//!
//! On an engine older than 1.29 every call does nothing and answers `None`, `false` or
//! [`AddedScene::None`].

use ackee_script_api::*;

use crate::Context;

/// A scene added to the world, from [`Context::add_scene`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneHandle(pub u32);

/// Where an added scene is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AddedScene {
    /// Not added: never, removed, or its file did not load.
    None,
    /// Its entities arrive at the end of the frame.
    Pending,
    /// Its entities are in the world.
    Loaded,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.29 calls: additive scenes and scene changes.
    pub fn has_streaming(&self) -> bool {
        self.api().abi_minor >= ACKEE_STREAMING_MINOR
    }

    /// Adds the scene at `path` (relative to the asset directory) at the end of the frame;
    /// `None` for an empty path or a world with no room for another.
    pub fn add_scene(&mut self, path: &str) -> Option<SceneHandle> {
        if !self.has_streaming() {
            return None;
        }
        // SAFETY: `path` is valid for its length.
        let handle =
            unsafe { (self.api().scene_add)(self.raw.host, path.as_ptr().cast(), path.len()) };
        (handle != 0).then_some(SceneHandle(handle))
    }

    /// Takes an added scene's entities away at the end of the frame. Whether it was added.
    pub fn remove_scene(&mut self, scene: SceneHandle) -> bool {
        // SAFETY: plain values.
        self.has_streaming() && unsafe { (self.api().scene_remove)(self.raw.host, scene.0) }
    }

    /// Where an added scene is.
    pub fn added_scene(&self, scene: SceneHandle) -> AddedScene {
        if !self.has_streaming() {
            return AddedScene::None;
        }
        // SAFETY: plain values.
        match unsafe { (self.api().scene_added_state)(self.raw.host, scene.0) } {
            ACKEE_SCENE_PENDING => AddedScene::Pending,
            ACKEE_SCENE_LOADED => AddedScene::Loaded,
            _ => AddedScene::None,
        }
    }

    /// Changes the scene to the one at `path` once it has preloaded; until then this scene
    /// runs on. False for an empty path, while a change is in progress, and on an older host.
    pub fn change_scene(&mut self, path: &str) -> bool {
        // SAFETY: `path` is valid for its length.
        self.has_streaming()
            && unsafe { (self.api().scene_change)(self.raw.host, path.as_ptr().cast(), path.len()) }
                == ACKEE_OK
    }

    /// How far the scene change in progress got, 0 to 1, never going back; `None` when none
    /// is in progress.
    pub fn scene_change_progress(&self) -> Option<f32> {
        if !self.has_streaming() {
            return None;
        }
        // SAFETY: plain values.
        let progress = unsafe { (self.api().scene_change_progress)(self.raw.host) };
        (progress >= 0.0).then_some(progress)
    }
}
