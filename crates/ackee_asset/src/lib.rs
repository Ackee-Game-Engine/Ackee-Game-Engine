//! Asset loading: meshes, materials and images on the CPU side.
//!
//! Phase 1 provides synchronous glTF 2.0 import. The asset server with async
//! loading, handles and hot reload arrives in Phase 3.

mod gltf_import;
mod mesh;

pub use gltf_import::load_gltf;
pub use mesh::{ImageData, MaterialData, MeshData, ModelData, Primitive};

use std::fmt;
use std::path::PathBuf;

#[derive(Debug)]
pub enum AssetError {
    Gltf { path: PathBuf, source: gltf::Error },
    Unsupported { path: PathBuf, reason: String },
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
            Self::Gltf { source, .. } => Some(source),
            Self::Unsupported { .. } => None,
        }
    }
}
