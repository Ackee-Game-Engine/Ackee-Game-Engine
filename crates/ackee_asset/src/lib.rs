//! Asset loading: meshes, materials and images on the CPU side.
//!
//! Loads go through [`ackee_vfs`], so they read mounted content packs as well as the disk.
//! [`AssetLoader`] loads and decodes in the background instead of blocking the caller.

pub mod animation;
pub mod cooked;
mod gltf_import;
mod loader;
mod mesh;
mod tangents;
mod texture;

pub use gltf_import::load_gltf;
pub use loader::{AssetLoader, Decode, LoadState};
pub use tangents::generate_tangents;
pub use texture::{ColorSpace, mip_level_count};

/// Loads a PNG or JPEG file as sRGB RGBA8.
pub fn load_image(path: impl AsRef<std::path::Path>) -> Result<ImageData, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    decode_image(path, &bytes)
}

/// Decodes PNG or JPEG bytes as sRGB RGBA8; `path` names them in errors.
pub fn decode_image(path: &std::path::Path, bytes: &[u8]) -> Result<ImageData, AssetError> {
    let image = image::load_from_memory(bytes)
        .map_err(|e| AssetError::Unsupported {
            path: path.to_owned(),
            reason: e.to_string(),
        })?
        .to_rgba8();
    Ok(ImageData {
        width: image.width(),
        height: image.height(),
        rgba8: image.into_raw(),
    })
}
pub use mesh::{ImageData, MaterialData, MeshData, ModelData, Primitive, TextureRef};

use std::fmt;
use std::path::PathBuf;

#[derive(Debug)]
pub enum AssetError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Gltf {
        path: PathBuf,
        source: gltf::Error,
    },
    Unsupported {
        path: PathBuf,
        reason: String,
    },
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "cannot read `{}`: {source}", path.display()),
            Self::Gltf { path, source } => {
                write!(f, "failed to load glTF `{}`: {source}", path.display())
            }
            Self::Unsupported { path, reason } => {
                write!(f, "unsupported asset `{}`: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for AssetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Gltf { source, .. } => Some(source),
            Self::Unsupported { .. } => None,
        }
    }
}
