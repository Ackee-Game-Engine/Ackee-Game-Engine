//! Light baking: fills a scene's light probe volumes with the indirect light a CPU path tracer
//! finds in it.
//!
//! - [`scene::gather`] turns a scene file into triangles (material base colors and emissive
//!   factors), lights in the renderer's units, the sky and the volumes to bake.
//! - [`bvh::Bvh`] answers the ray queries.
//! - [`tracer::bake_volume`] traces each probe (in parallel, with fixed seeds, so bakes are
//!   deterministic).
//!
//! [`bake_scene_file`] does all of it for a scene on disk; `ackee bake` and the editor's Bake
//! Lighting call it.
//!
//! The same BVH answers a second question for a different customer:
//! [`sky_exposure::bake_sky_exposure`] fills a terrain's sky-exposure and puddle map, which
//! `ackee cook` writes beside the manifest and the weather's surface grid reads.

pub mod bvh;
pub mod scene;
pub mod sky_exposure;
pub mod tracer;

use std::path::{Path, PathBuf};

use ackee_asset::probes::ProbeVolumeData;
use ackee_scene::format::SceneFile;

pub use tracer::BakeSettings;

/// A baked volume and the file it belongs in.
#[derive(Debug, Clone, PartialEq)]
pub struct BakedVolume {
    /// The entity's name, if it has one.
    pub name: Option<String>,
    /// Where to write it: the volume's `file` joined to the asset directory.
    pub path: PathBuf,
    pub data: ProbeVolumeData,
}

impl BakedVolume {
    /// Writes the cooked probe data.
    pub fn write(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(
            &self.path,
            ackee_asset::cooked::encode_light_probes(&self.data),
        )
        .map_err(|e| format!("cannot write `{}`: {e}", self.path.display()))
    }
}

/// Bakes every light probe volume of a scene (with its prefabs resolved against
/// `asset_root`). Nothing is written.
pub fn bake_scene(scene: &SceneFile, asset_root: &Path) -> Result<Vec<BakedVolume>, String> {
    let scene = scene
        .resolve_prefabs(asset_root)
        .map_err(|e| e.to_string())?;
    let (bake_scene, volumes) = scene::gather(&scene, asset_root)?;
    Ok(volumes
        .into_iter()
        .map(|volume| {
            let counts = ProbeVolumeData::counts_for(volume.desc.size, volume.desc.spacing);
            let settings = BakeSettings {
                samples: volume.desc.samples.max(1),
                bounces: volume.desc.bounces,
                ..Default::default()
            };
            let data =
                tracer::bake_volume(&bake_scene, volume.min(), volume.max(), counts, settings);
            BakedVolume {
                name: volume.name,
                path: asset_root.join(&volume.desc.file),
                data,
            }
        })
        .collect())
}

/// Bakes a scene file's volumes (asset paths relative to its directory) and writes them.
pub fn bake_scene_file(path: &Path) -> Result<Vec<BakedVolume>, String> {
    let scene = SceneFile::load(path).map_err(|e| e.to_string())?;
    let root = path.parent().unwrap_or(Path::new("."));
    let baked = bake_scene(&scene, root)?;
    for volume in &baked {
        volume.write()?;
    }
    Ok(baked)
}
