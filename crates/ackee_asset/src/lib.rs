//! Asset loading: meshes, materials and images on the CPU side.
//!
//! Loads go through [`ackee_vfs`], so they read mounted content packs as well as the disk.
//! [`AssetLoader`] loads and decodes in the background instead of blocking the caller.

pub mod animation;
pub mod animation_compression;
pub mod atmosphere;
pub mod cooked;
mod cooked_texture;
pub mod environment;
pub mod extensions;
pub mod face;
mod gltf_export;
mod gltf_import;
pub mod gpu_tools;
pub mod ies;
mod loader;
pub mod lut;
mod mesh;
pub mod meshlets;
pub mod micromap;
pub mod probes;
pub mod skin_sections;
pub mod sky;
pub mod sky_exposure;
mod source_image;
mod tangents;
pub mod test_human;
mod texture;
pub mod vat;
pub mod virtual_geometry;

pub use cooked_texture::{
    CookedTexture, DEFAULT_STREAM_MIN_SIZE, GPU_BLOCK_PSNR, MipSource, STREAM_TAIL_SIZE,
    StreamedTexture, TextureData, TextureEncoding, TextureUsage,
};
pub use extensions::{MaterialExtensions, TextureTransform};
pub use gltf_export::export_glb;
pub use gltf_import::{load_gltf, load_gltf_slice};
pub use loader::{AssetLoader, Decode, LoadState};
pub use source_image::{SourceImage, SourceTexels};
pub use tangents::generate_tangents;
pub use texture::{
    ChannelSource, ColorSpace, MipFilter, TEXTURE_EXTENSIONS, TextureCompression,
    TextureProcessing, is_texture_file, mip_level_count,
};

/// Loads an image file (any of the [`TEXTURE_EXTENSIONS`]) as sRGB RGBA8.
pub fn load_image(path: impl AsRef<std::path::Path>) -> Result<ImageData, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    decode_image(path, &bytes)
}

/// Loads a baked light probe volume (written by `ackee bake`).
pub fn load_light_probes(
    path: impl AsRef<std::path::Path>,
) -> Result<probes::ProbeVolumeData, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    cooked::decode_light_probes(&bytes).map_err(|reason| AssetError::Unsupported {
        path: path.to_owned(),
        reason,
    })
}

/// Loads a baked sky-exposure map (written by `ackee cook` beside its terrain manifest).
pub fn load_sky_exposure(
    path: impl AsRef<std::path::Path>,
) -> Result<sky_exposure::SkyExposure, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    cooked::decode_sky_exposure(&bytes).map_err(|reason| AssetError::Unsupported {
        path: path.to_owned(),
        reason,
    })
}

/// Loads image-based lighting: a cooked environment from a pack as it is, or an HDR image
/// cooked now with the default [`environment::EnvironmentSettings`].
pub fn load_environment(
    path: impl AsRef<std::path::Path>,
) -> Result<environment::Environment, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    let unsupported = |reason| AssetError::Unsupported {
        path: path.to_owned(),
        reason,
    };
    if cooked::is_cooked_environment(&bytes) {
        return cooked::decode_environment(&bytes).map_err(unsupported);
    }
    // A sky asset (Phase 50): its image, turned, tinted and exposed as it says.
    if path.to_string_lossy().ends_with(".sky.ron") {
        let text = std::str::from_utf8(&bytes).map_err(|e| unsupported(e.to_string()))?;
        let asset = sky::SkyAsset::parse(text).map_err(unsupported)?;
        let source = sky::load_source(&asset, path).map_err(unsupported)?;
        return Ok(sky::cook(&asset, &source).environment);
    }
    let image = environment::HdrImage::decode(&bytes).map_err(unsupported)?;
    Ok(environment::Environment::from_equirectangular(
        &image,
        Default::default(),
    ))
}

/// Loads an image file at the precision it was stored in, for a cook or a loose load that
/// builds its own mip chain (see [`SourceImage`]).
pub fn load_source_image(path: impl AsRef<std::path::Path>) -> Result<SourceImage, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    SourceImage::decode(path, &bytes)
}

/// Loads a texture: a cooked texture from a pack as it is, or an image file decoded.
pub fn load_texture(path: impl AsRef<std::path::Path>) -> Result<TextureData, AssetError> {
    let path = path.as_ref();
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    decode_texture(path, &bytes)
}

/// Decodes cooked texture or image bytes; `path` names them in errors.
pub fn decode_texture(path: &std::path::Path, bytes: &[u8]) -> Result<TextureData, AssetError> {
    if cooked::is_cooked_texture(bytes) {
        // A streamed texture's levels are side entries named from its own.
        return cooked::decode_texture_data(bytes, &path.to_string_lossy()).map_err(|reason| {
            AssetError::Unsupported {
                path: path.to_owned(),
                reason,
            }
        });
    }
    decode_image(path, bytes).map(TextureData::Image)
}

/// Decodes image bytes as sRGB RGBA8 (or the first level of a cooked texture); `path` names
/// them in errors, and its extension says what they are when the bytes do not.
///
/// A 16-bit image is rounded to eight bits, and a floating-point one (EXR) is linear light
/// and so is encoded as sRGB, clamped to one.
pub fn decode_image(path: &std::path::Path, bytes: &[u8]) -> Result<ImageData, AssetError> {
    if cooked::is_cooked_texture(bytes) {
        return decode_texture(path, bytes).map(|texture| texture.image().into_owned());
    }
    SourceImage::decode(path, bytes).map(|image| image.into_rgba8(ColorSpace::Srgb))
}
pub use mesh::{
    AlphaMode, ImageData, MaterialData, MeshData, ModelData, MorphTarget, Primitive, TextureRef,
};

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
