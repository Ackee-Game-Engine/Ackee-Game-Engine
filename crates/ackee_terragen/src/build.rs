//! Building a stacked terrain's tiles from its stack (Phase 51j): what the cook and the player
//! do with a terrain whose generator graph, splines, rules and scatter are committed instead
//! of its tiles.

use std::path::Path;

use ackee_terrain::stack::StackSource;
use ackee_terrain::{TerrainAsset, TerrainManifest, tile_path};

use crate::graph::Graph;
use crate::stack::StackContext;

/// What [`build_tiles`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Built {
    /// Whether the tiles were built (false: they were on disk and matched the manifest).
    pub built: bool,
    pub tiles: usize,
}

/// How the built tiles are held to the manifest's hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hashes {
    /// The tiles must hash as the manifest records (all-zero hashes are filled in): what the
    /// cook and the player use, so a terrain built on one machine is the one built on another.
    Check,
    /// The manifest takes the new hashes (`ackee terrain build`, the editor).
    Update,
}

/// The size and height range a stack's first generator graph gives, for a terrain no scene
/// places.
pub fn dimensions_from_stack(
    manifest: &Path,
    stack_manifest: &TerrainManifest,
) -> Option<(f32, f32)> {
    let dir = manifest.parent().unwrap_or(Path::new(""));
    stack_manifest
        .stack
        .iter()
        .find_map(|layer| match &layer.source {
            StackSource::Generator { graph } => {
                let text = ackee_vfs::read_to_string(dir.join(graph)).ok()?;
                let graph = Graph::parse(&text).ok()?;
                Some((graph.world_size, graph.height_range))
            }
            _ => None,
        })
}

/// Whether every tile file is there and the manifest has its hashes. (Loading a tile checks
/// its hash, so a file changed since is still caught, when it is streamed.)
pub fn tiles_present(manifest_path: &Path, manifest: &TerrainManifest) -> bool {
    manifest.hashes.iter().all(|&h| h != 0)
        && manifest
            .stored_coords()
            .into_iter()
            .all(|(x, z)| ackee_vfs::is_file(tile_path(manifest_path, x, z)))
}

/// Builds a stacked terrain's tiles (and biome map) beside its manifest when they are missing
/// or stale. A terrain without a stack is left alone.
pub fn build_tiles(
    manifest_path: &Path,
    world_size: f32,
    height_range: f32,
    hashes: Hashes,
) -> Result<Built, String> {
    let manifest = TerrainManifest::load(manifest_path).map_err(|e| e.to_string())?;
    if manifest.stack.is_empty()
        || (hashes == Hashes::Check && tiles_present(manifest_path, &manifest))
    {
        return Ok(Built::default());
    }
    let mut asset = TerrainAsset::new(manifest.tiles, manifest.layers.clone());
    let recorded = manifest.hashes.clone();
    asset.manifest = manifest;
    let mut context = StackContext::load(
        manifest_path,
        &asset.manifest.stack,
        asset.manifest.tiles,
        world_size,
        height_range,
    )?;
    context.rebuild(&mut asset, None)?;
    if hashes == Hashes::Check && recorded.iter().any(|&h| h != 0) {
        for (x, z) in asset.manifest.tile_coords() {
            let index = asset.manifest.tile_index(x, z);
            if asset.manifest.hashes[index] != recorded[index] {
                return Err(format!(
                    "`{}`: tile ({x}, {z}) built from the stack hashes {:016x}, but the manifest records {:016x}; \
                     the stack's files changed since the manifest was written (run `ackee terrain build` on it to rebuild the tiles and record their hashes)",
                    manifest_path.display(),
                    asset.manifest.hashes[index],
                    recorded[index]
                ));
            }
        }
    }
    asset.save(manifest_path).map_err(|e| e.to_string())?;
    if let Some(biome) = &context.biome {
        let path = ackee_terrain::biome_path(manifest_path);
        biome
            .save(&path)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(Built {
        built: true,
        tiles: asset.manifest.tile_count(),
    })
}
