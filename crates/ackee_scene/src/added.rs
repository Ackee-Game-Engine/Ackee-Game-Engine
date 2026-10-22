//! Scenes added to the world beside the one it was loaded from (Phase 43a).
//!
//! `scene_add(path)` answers a handle at once and the scene's entities arrive at the end of the
//! frame, as a scene load does; `scene_remove(handle)` takes exactly those entities away again at
//! the end of a frame, through the same cleanup a despawn does. What makes "exactly" possible is
//! the scene's id namespace ([`crate::ids::NAMESPACE_SHIFT`]): every entity its load spawns has
//! an id in it, so which entities are the scene's is a property of their ids, kept through saves
//! with nothing else written down.

use crate::format::AddedSceneDesc;
use crate::ids::MAX_NAMESPACES;

/// One added scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedScene {
    pub handle: u32,
    /// Its file, relative to the asset directory.
    pub path: String,
    pub namespace: u64,
    /// Whether its entities have arrived (they do at the end of the frame it was added in).
    pub loaded: bool,
}

/// The scenes added to the world, and what is waiting for the end of the frame. A world
/// resource; a scene load or reload clears it with the scene.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddedScenes {
    next_handle: u32,
    pub scenes: Vec<AddedScene>,
    /// Handles to take away at the end of the frame.
    pub removing: Vec<AddedScene>,
}

impl AddedScenes {
    /// Adds the scene at `path`: its handle, its entities to come at the end of the frame.
    /// `None` when every namespace is taken.
    pub fn add(&mut self, path: &str) -> Option<u32> {
        let namespace = (1..=MAX_NAMESPACES).find(|n| {
            !self.scenes.iter().any(|s| s.namespace == *n)
                && !self.removing.iter().any(|s| s.namespace == *n)
        })?;
        self.next_handle += 1;
        let handle = self.next_handle;
        self.scenes.push(AddedScene {
            handle,
            path: path.to_owned(),
            namespace,
            loaded: false,
        });
        Some(handle)
    }

    /// Adds the scene at `path` in a namespace another machine chose: a networked client
    /// taking the server's scenes (Phase 43e). Its handle; `None` when an added scene already
    /// has the namespace, or it is out of range. A namespace being removed this frame may be
    /// taken again: the removal goes first at the end of the frame.
    pub fn add_in(&mut self, namespace: u64, path: &str) -> Option<u32> {
        if !(1..=MAX_NAMESPACES).contains(&namespace)
            || self.scenes.iter().any(|s| s.namespace == namespace)
        {
            return None;
        }
        self.next_handle += 1;
        let handle = self.next_handle;
        self.scenes.push(AddedScene {
            handle,
            path: path.to_owned(),
            namespace,
            loaded: false,
        });
        Some(handle)
    }

    /// Takes an added scene away at the end of the frame. Whether it was there.
    pub fn remove(&mut self, handle: u32) -> bool {
        let Some(index) = self.scenes.iter().position(|s| s.handle == handle) else {
            return false;
        };
        let scene = self.scenes.remove(index);
        self.removing.push(scene);
        true
    }

    /// The scenes still to arrive, in the order they were added.
    pub fn pending(&self) -> impl Iterator<Item = &AddedScene> + '_ {
        self.scenes.iter().filter(|s| !s.loaded)
    }

    /// The added scenes as a save records them: the ones whose entities have arrived.
    pub fn to_descs(&self) -> Vec<AddedSceneDesc> {
        self.scenes
            .iter()
            .filter(|s| s.loaded)
            .map(|s| AddedSceneDesc {
                path: s.path.clone(),
                namespace: s.namespace,
                handle: s.handle,
            })
            .collect()
    }

    /// The added scenes a save recorded, already in the world (their entities came with the
    /// save).
    pub fn from_descs(descs: &[AddedSceneDesc]) -> Self {
        Self {
            next_handle: descs.iter().map(|d| d.handle).max().unwrap_or(0),
            scenes: descs
                .iter()
                .map(|d| AddedScene {
                    handle: d.handle,
                    path: d.path.clone(),
                    namespace: d.namespace,
                    loaded: true,
                })
                .collect(),
            removing: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespaces_are_handed_out_and_taken_back() {
        let mut added = AddedScenes::default();
        let a = added.add("a.ron").unwrap();
        let b = added.add("b.ron").unwrap();
        assert_eq!((a, b), (1, 2));
        assert_eq!(added.scenes[1].namespace, 2);
        assert!(added.remove(a));
        assert!(!added.remove(a), "once");
        // Not reused while its entities are still to be taken away.
        let c = added.add("c.ron").unwrap();
        assert_eq!(added.scenes.last().unwrap().namespace, 3);
        added.removing.clear();
        let d = added.add("d.ron").unwrap();
        assert_eq!(added.scenes.last().unwrap().namespace, 1, "free again");
        assert_eq!((c, d), (3, 4), "handles are never reused");
        // A save records the scenes whose entities have arrived; none have yet.
        assert!(added.to_descs().is_empty());
        for scene in &mut added.scenes {
            scene.loaded = true;
        }
        let saved = AddedScenes::from_descs(&added.to_descs());
        assert_eq!(saved.scenes.len(), 3);
        assert!(saved.scenes.iter().all(|s| s.loaded));
    }
}
