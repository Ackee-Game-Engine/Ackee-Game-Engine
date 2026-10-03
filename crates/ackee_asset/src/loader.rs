//! Loading assets without blocking the frame: [`AssetLoader`] reads through
//! [`ackee_vfs::read_async`], decodes from bytes on the I/O workers, and is polled once per
//! frame.
//!
//! ```no_run
//! # use ackee_asset::{AssetLoader, ImageData, LoadState};
//! let mut images = AssetLoader::<ImageData>::new();
//! images.load("textures/ship.png");
//! // every frame:
//! for path in images.poll() {
//!     if let LoadState::Loaded(image) = images.state(&path) {
//!         // upload `image`
//!     }
//! }
//! ```

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_vfs::{Pending, spawn_blocking};

use crate::{AssetError, ImageData, ModelData};

/// An asset type that can be decoded from a file's bytes.
pub trait Decode: Sized + Send + Sync + 'static {
    /// Decodes `bytes`, the contents of `path` (for error messages and relative references).
    fn decode(path: &Path, bytes: Vec<u8>) -> Result<Self, AssetError>;
}

impl Decode for ImageData {
    fn decode(path: &Path, bytes: Vec<u8>) -> Result<Self, AssetError> {
        crate::decode_image(path, &bytes)
    }
}

impl Decode for ModelData {
    /// Cooked models decode from the bytes; glTF files load through the VFS on the worker, so
    /// external buffers and images resolve relative to the file.
    fn decode(path: &Path, bytes: Vec<u8>) -> Result<Self, AssetError> {
        if crate::cooked::is_cooked_model(&bytes) {
            return crate::cooked::decode_model_at(&bytes, &path.to_string_lossy()).map_err(
                |reason| AssetError::Unsupported {
                    path: path.to_owned(),
                    reason,
                },
            );
        }
        crate::load_gltf(path)
    }
}

impl Decode for String {
    fn decode(path: &Path, bytes: Vec<u8>) -> Result<Self, AssetError> {
        String::from_utf8(bytes).map_err(|e| AssetError::Unsupported {
            path: path.to_owned(),
            reason: e.to_string(),
        })
    }
}

/// Where an asset is.
#[derive(Debug)]
pub enum LoadState<T> {
    Loading,
    Loaded(Arc<T>),
    Failed(Arc<AssetError>),
    /// Never requested.
    Unknown,
}

impl<T> Clone for LoadState<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Loading => Self::Loading,
            Self::Loaded(value) => Self::Loaded(Arc::clone(value)),
            Self::Failed(error) => Self::Failed(Arc::clone(error)),
            Self::Unknown => Self::Unknown,
        }
    }
}

enum Stage<T> {
    Reading(Pending<io::Result<Vec<u8>>>),
    Decoding(Pending<Result<T, AssetError>>),
    Loaded(Arc<T>),
    Failed(Arc<AssetError>),
}

/// Loads assets of one type in the background, by path. Loading a path twice shares the
/// result.
pub struct AssetLoader<T> {
    entries: HashMap<PathBuf, Stage<T>>,
}

impl<T> std::fmt::Debug for AssetLoader<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetLoader")
            .field("assets", &self.entries.len())
            .field("pending", &self.pending())
            .finish()
    }
}

impl<T> AssetLoader<T> {
    /// Loads still in progress.
    pub fn pending(&self) -> usize {
        self.entries
            .values()
            .filter(|stage| matches!(stage, Stage::Reading(_) | Stage::Decoding(_)))
            .count()
    }
}

impl<T> Default for AssetLoader<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<T: Decode> AssetLoader<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts loading `path` unless it is already loading or loaded.
    pub fn load(&mut self, path: impl AsRef<Path>) {
        let path = ackee_vfs::lexical_normalize(path.as_ref());
        if let std::collections::hash_map::Entry::Vacant(entry) = self.entries.entry(path) {
            let read = ackee_vfs::read_async(entry.key());
            entry.insert(Stage::Reading(read));
        }
    }

    /// Loads `path` again (its file changed, say). Until the new value arrives, the path is
    /// loading; callers that need the old value keep their `Arc`.
    pub fn reload(&mut self, path: impl AsRef<Path>) {
        let path = ackee_vfs::lexical_normalize(path.as_ref());
        self.entries.remove(&path);
        self.load(path);
    }

    /// Advances loads; returns the paths that finished (loaded or failed) since the last poll.
    pub fn poll(&mut self) -> Vec<PathBuf> {
        let mut finished = Vec::new();
        for (path, stage) in &mut self.entries {
            let was_pending = matches!(stage, Stage::Reading(_) | Stage::Decoding(_));
            if let Stage::Reading(read) = stage
                && let Some(result) = read.try_take()
            {
                *stage = match result {
                    Ok(bytes) => {
                        let owned = path.clone();
                        Stage::Decoding(spawn_blocking(move || T::decode(&owned, bytes)))
                    }
                    Err(source) => Stage::Failed(Arc::new(AssetError::Io {
                        path: path.clone(),
                        source,
                    })),
                };
            }
            if let Stage::Decoding(decode) = stage
                && let Some(result) = decode.try_take()
            {
                *stage = match result {
                    Ok(value) => Stage::Loaded(Arc::new(value)),
                    Err(error) => Stage::Failed(Arc::new(error)),
                };
            }
            if was_pending && matches!(stage, Stage::Loaded(_) | Stage::Failed(_)) {
                finished.push(path.clone());
            }
        }
        finished
    }

    pub fn state(&self, path: impl AsRef<Path>) -> LoadState<T> {
        match self
            .entries
            .get(&ackee_vfs::lexical_normalize(path.as_ref()))
        {
            None => LoadState::Unknown,
            Some(Stage::Reading(_) | Stage::Decoding(_)) => LoadState::Loading,
            Some(Stage::Loaded(value)) => LoadState::Loaded(Arc::clone(value)),
            Some(Stage::Failed(error)) => LoadState::Failed(Arc::clone(error)),
        }
    }

    /// The asset, once loaded.
    pub fn get(&self, path: impl AsRef<Path>) -> Option<Arc<T>> {
        match self.state(path) {
            LoadState::Loaded(value) => Some(value),
            _ => None,
        }
    }

    /// Polls until nothing is pending, returning everything that finished (tools and tests;
    /// frames should poll).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn finish_all(&mut self) -> Vec<PathBuf> {
        let mut finished = Vec::new();
        loop {
            finished.extend(self.poll());
            if self.pending() == 0 {
                return finished;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_vfs::{Pack, PackWriter};

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn images_load_in_the_background_from_packs_and_disk() {
        let dir = std::env::temp_dir().join(format!("ackee_asset_loader_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.png"), png(3, 2, [0, 255, 0, 255])).unwrap();
        std::fs::write(dir.join("broken.png"), b"not a png").unwrap();
        let root = dir.join("content");
        let mut writer = PackWriter::new();
        writer
            .add("packed.png", png(2, 2, [255, 0, 0, 255]), true)
            .unwrap();
        ackee_vfs::mount(&root, Pack::from_bytes(writer.to_bytes()).unwrap());

        let mut images = AssetLoader::<ImageData>::new();
        for name in ["disk.png", "broken.png", "missing.png"] {
            images.load(dir.join(name));
        }
        images.load(root.join("packed.png"));
        images.load(root.join("./packed.png"));
        assert_eq!(images.pending(), 4, "the same path loads once");
        assert!(matches!(
            images.state(dir.join("disk.png")),
            LoadState::Loading
        ));

        let mut finished = images.finish_all();
        finished.sort();
        assert_eq!(finished.len(), 4);
        assert!(images.poll().is_empty(), "each load finishes once");

        let packed = images.get(root.join("packed.png")).unwrap();
        assert_eq!((packed.width, packed.height), (2, 2));
        assert_eq!(&packed.rgba8[..4], &[255, 0, 0, 255]);
        let disk = images.get(dir.join("disk.png")).unwrap();
        assert_eq!(
            *disk,
            crate::load_image(dir.join("disk.png")).unwrap(),
            "same as a blocking load"
        );
        match images.state(dir.join("broken.png")) {
            LoadState::Failed(error) => assert!(matches!(*error, AssetError::Unsupported { .. })),
            other => panic!("{other:?}"),
        }
        match images.state(dir.join("missing.png")) {
            LoadState::Failed(error) => assert!(matches!(*error, AssetError::Io { .. })),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            images.state(dir.join("never.png")),
            LoadState::Unknown
        ));

        // Reloading picks up the new file.
        std::fs::write(dir.join("disk.png"), png(5, 1, [0, 0, 255, 255])).unwrap();
        images.reload(dir.join("disk.png"));
        assert_eq!(images.finish_all(), [dir.join("disk.png")]);
        assert_eq!(images.get(dir.join("disk.png")).unwrap().width, 5);
        assert_eq!(
            disk.width, 3,
            "the old value stays valid for whoever holds it"
        );

        ackee_vfs::unmount(&root);
        let _ = std::fs::remove_dir_all(dir);
    }
}
