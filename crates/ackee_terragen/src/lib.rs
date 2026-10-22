//! Procedural terrain (Phase 51).
//!
//! - [`graph`]: `*.terraingen.ron` generator graphs of noise, shapes, filters, erosion and
//!   hydrology nodes, evaluated by [`eval`] without seams: hydrology over the whole terrain,
//!   everything else over any region with exactly the margin it needs.
//! - [`erosion`] and [`hydrology`]: the neighbourhood operations the graphs run.
//! - [`generate`] writes a graph's tiles into a [`TerrainAsset`]: heights, splat weights and
//!   foliage density. Neighbouring tiles share their edge samples exactly, as evaluated.

pub mod apply;
pub mod build;
pub mod erosion;
pub mod eval;
pub mod field;
pub mod gpu;
pub mod graph;
pub mod heightmap;
pub mod hydrology;
pub mod math;
pub mod noise;
pub mod rules;
pub mod runtime;
pub mod scatter;
pub mod spline;
pub mod spline_mesh;
pub mod stack;

use ackee_terrain::{
    CELL_RESOLUTION, MAX_LAYERS, TerrainAsset, TerrainLayer, TileData, VERTEX_RESOLUTION,
};
use rayon::prelude::*;

pub use eval::{Mode, Prepared};
pub use field::{Field, Rect};
pub use graph::{Graph, Images, TileFields};

/// A normalized height as a tile's sample.
pub fn quantize(height: f32) -> u16 {
    (height.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// Writes one tile's fields into tile data: heights, splat weights normalized with layer 0
/// taking what the masks leave, and density.
pub fn write_tile(fields: &TileFields, tile: &mut TileData) {
    let n = VERTEX_RESOLUTION;
    for row in 0..n {
        for column in 0..n {
            let (x, z) = (column as usize, row as usize);
            tile.set_height(column, row, quantize(fields.height.get(x, z)));
            let mut weights = [0.0f32; MAX_LAYERS];
            for (layer, mask) in &fields.splat {
                if *layer < MAX_LAYERS {
                    weights[*layer] = (weights[*layer] + mask.get(x, z).clamp(0.0, 1.0)).min(1.0);
                }
            }
            // Later masks paint over earlier ones: scale what is below each by what is left.
            let mut left = 1.0f32;
            let mut out = [0u8; MAX_LAYERS];
            for (layer, _) in fields.splat.iter().rev() {
                if *layer >= MAX_LAYERS || *layer == 0 {
                    continue;
                }
                let w = weights[*layer] * left;
                left -= w;
                weights[*layer] = 0.0;
                out[*layer] = out[*layer].saturating_add((w * 255.0).round() as u8);
            }
            let used: u32 = out.iter().map(|&w| u32::from(w)).sum();
            out[0] = 255u32.saturating_sub(used) as u8;
            tile.set_splat(column, row, out);
            if let Some(density) = &fields.density
                && column < CELL_RESOLUTION
                && row < CELL_RESOLUTION
            {
                tile.set_density(
                    column,
                    row,
                    (density.get(x, z).clamp(0.0, 1.0) * 255.0).round() as u8,
                );
            }
        }
    }
}

/// A generated terrain and, if the graph has a biome output, its biome map.
#[derive(Debug, Clone)]
pub struct Generated {
    pub asset: TerrainAsset,
    pub biome: Option<ackee_terrain::BiomeMap>,
}

/// Evaluates every tile of a graph (in parallel, each on its own) into a new terrain.
pub fn generate(
    graph: &Graph,
    images: &Images,
    layers: Vec<TerrainLayer>,
) -> Result<Generated, String> {
    let mut asset = TerrainAsset::new(graph.tiles, layers);
    let biomes = regenerate(graph, images, &mut asset, None)?;
    let biome = graph
        .outputs
        .biome
        .is_some()
        .then(|| apply::biome_map_from_tiles(graph.tiles, &biomes));
    Ok(Generated { asset, biome })
}

/// Evaluates the tiles named (every tile for `None`) into an existing terrain and rehashes it.
/// Tiles left out keep what they had, so editing a corner rewrites the corner. Returns the
/// evaluated tiles' biome fields, if the graph has a biome output.
pub fn regenerate(
    graph: &Graph,
    images: &Images,
    asset: &mut TerrainAsset,
    only: Option<&[(u32, u32)]>,
) -> Result<std::collections::HashMap<(u32, u32), Field>, String> {
    let prepared = graph.prepare(images)?;
    regenerate_prepared(&prepared, asset, only)
}

/// [`regenerate`] from a graph already prepared.
pub fn regenerate_prepared(
    prepared: &Prepared,
    asset: &mut TerrainAsset,
    only: Option<&[(u32, u32)]>,
) -> Result<std::collections::HashMap<(u32, u32), Field>, String> {
    let graph = prepared.graph();
    if asset.manifest.tiles != graph.tiles {
        return Err(format!(
            "the graph is {:?} tiles and the terrain {:?}",
            graph.tiles, asset.manifest.tiles
        ));
    }
    let coords: Vec<(u32, u32)> = match only {
        Some(list) => list.to_vec(),
        None => asset.manifest.tile_coords().collect(),
    };
    let evaluated: Vec<((u32, u32), TileFields)> = ackee_core::tasks::install(|| {
        coords
            .par_iter()
            .map(|&(x, z)| prepared.tile(x, z).map(|f| ((x, z), f)))
            .collect::<Result<_, String>>()
    })?;
    let mut biomes = std::collections::HashMap::new();
    for ((x, z), fields) in evaluated {
        write_tile(&fields, asset.tile_mut(x, z));
        if let Some(biome) = fields.biome {
            biomes.insert((x, z), biome);
        }
    }
    asset.update_hashes();
    // Nothing is stitched: tiles that share an edge evaluated the same samples.
    asset
        .check_seams()
        .map_err(|e| format!("the generated tiles do not meet: {e}"))?;
    Ok(biomes)
}

/// The stamp images a graph names, read from beside it (`dir`).
pub fn stamp_images(graph: &Graph, dir: &std::path::Path) -> Result<Images, String> {
    let mut images = Images::new();
    for node in &graph.nodes {
        if let graph::Op::Stamp { image, .. } = &node.op
            && !images.contains_key(image)
        {
            let path = dir.join(image);
            let bytes = ackee_vfs::read(&path)
                .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
            let picture = image::load_from_memory(&bytes)
                .map_err(|e| format!("cannot decode `{}`: {e}", path.display()))?
                .into_luma8();
            images.insert(image.clone(), picture);
        }
    }
    Ok(images)
}
