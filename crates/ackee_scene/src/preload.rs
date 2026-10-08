//! Assets gameplay asked to have loaded ahead of time (Phase 32b, ABI 1.23).
//!
//! Gameplay names an asset -- a prefab, a scene, a model or a texture, relative to the asset
//! directory -- and the engine decodes it and everything it names on the I/O workers into its
//! asset cache, so that a later spawn of it loads nothing. [`AssetPreloads`] is the shared half:
//! what was asked for and how far each got. The engine starts the requests at the end of the
//! frame they were made in and moves their states along as the workers finish.

use std::collections::BTreeMap;

/// How far a preload got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreloadState {
    /// Decoding on the I/O workers.
    Loading,
    /// Decoded and in the asset cache.
    Ready,
    /// The file, or something it names, could not be read or decoded (the log says what).
    Failed,
}

/// One asset gameplay asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preload {
    pub state: PreloadState,
    /// The scene it was asked for in ([`AssetPreloads::scene`] then): it is kept until that
    /// scene is replaced.
    pub scene: u64,
    /// What it named that the cache lacked, and how much of that is decoded: `(0, 0)` until
    /// the listing is back (Phase 43d).
    pub decoded: (u32, u32),
}

/// What gameplay asked to have preloaded, by the path it named (normalized with
/// [`preload_key`]), as a world resource.
#[derive(Debug, Clone, Default)]
pub struct AssetPreloads {
    entries: BTreeMap<String, Preload>,
    /// Asked for since the engine last looked, in the order asked.
    requested: Vec<String>,
    /// Counts the scenes that have replaced one another, so an entry knows which one it
    /// belongs to.
    scene: u64,
}

impl AssetPreloads {
    /// Asks for an asset. False (and nothing changes) when it was already asked for in this
    /// scene, or the path is empty.
    pub fn request(&mut self, path: &str) -> bool {
        let key = preload_key(path);
        if key.is_empty() || self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(
            key.clone(),
            Preload {
                state: PreloadState::Loading,
                scene: self.scene,
                decoded: (0, 0),
            },
        );
        self.requested.push(key);
        true
    }

    /// How far a preload got; `None` for an asset nothing asked for.
    pub fn state(&self, path: &str) -> Option<PreloadState> {
        self.entries
            .get(&preload_key(path))
            .map(|entry| entry.state)
    }

    /// How far a preload got, 0 to 1, for a loading screen's bar: the share of what it names
    /// that is decoded, 1 once it is ready (or has failed). It never goes back. `None` for an
    /// asset nothing asked for.
    pub fn progress(&self, path: &str) -> Option<f32> {
        let entry = self.entries.get(&preload_key(path))?;
        Some(match entry.state {
            PreloadState::Ready | PreloadState::Failed => 1.0,
            PreloadState::Loading => match entry.decoded {
                (_, 0) => 0.0,
                // Short of 1 while anything is left: the last of it lands with `Ready`.
                (done, total) => (done as f32 / total as f32).min(0.99),
            },
        })
    }

    /// Records how much of what a preload names is decoded, by its key.
    pub fn set_decoded(&mut self, key: &str, done: u32, total: u32) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.decoded = (done.min(total), total);
        }
    }

    /// The requests made since the last call, in the order they were made.
    pub fn take_requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.requested)
    }

    /// Sets a preload's state, by its key.
    pub fn set_state(&mut self, key: &str, state: PreloadState) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.state = state;
        }
    }

    /// Every preload asked for, by key.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Preload)> {
        self.entries
            .iter()
            .map(|(key, entry)| (key.as_str(), entry))
    }

    /// The scene now playing, as preloads count them.
    pub fn scene(&self) -> u64 {
        self.scene
    }

    /// A scene has replaced the one before it: forgets what that scene (and any before it)
    /// asked for, and returns those keys. What the new scene asks for from now on is its own.
    pub fn scene_replaced(&mut self) -> Vec<String> {
        let leaving = self.scene;
        self.scene += 1;
        let gone: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.scene <= leaving)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &gone {
            self.entries.remove(key);
        }
        self.requested.retain(|key| !gone.contains(key));
        gone
    }
}

/// The key a path is kept under: forward slashes, no `./` and no doubled separators, so
/// `prefabs\boss.ron` and `./prefabs/boss.ron` are one asset.
pub fn preload_key(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_asset_however_it_is_written() {
        let mut preloads = AssetPreloads::default();
        assert!(preloads.request("prefabs/boss.ron"));
        assert!(!preloads.request("./prefabs\\boss.ron"));
        assert!(!preloads.request(""));
        assert_eq!(
            preloads.state("prefabs//boss.ron"),
            Some(PreloadState::Loading)
        );
        assert_eq!(preloads.take_requests(), vec!["prefabs/boss.ron"]);
        assert!(preloads.take_requests().is_empty());
        preloads.set_state("prefabs/boss.ron", PreloadState::Ready);
        assert_eq!(
            preloads.state("prefabs/boss.ron"),
            Some(PreloadState::Ready)
        );
        assert_eq!(preloads.state("prefabs/other.ron"), None);
    }

    #[test]
    fn a_replaced_scene_takes_its_preloads_with_it() {
        let mut preloads = AssetPreloads::default();
        preloads.request("a.ron");
        let gone = preloads.scene_replaced();
        assert_eq!(gone, vec!["a.ron"]);
        assert!(preloads.take_requests().is_empty());
        assert_eq!(preloads.state("a.ron"), None);
        // The new scene's own are kept through the next change only if it is not replaced.
        preloads.request("b.ron");
        assert_eq!(preloads.entries().next().unwrap().1.scene, 1);
        assert_eq!(preloads.scene_replaced(), vec!["b.ron"]);
    }
}
