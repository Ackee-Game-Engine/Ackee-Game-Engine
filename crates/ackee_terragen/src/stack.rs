//! Evaluating a terrain's layer stack into its tiles (Phase 51a).
//!
//! Each tile starts flat at 0, painted with layer 0, and every visible layer is applied in
//! order: its heights by its blend mode at its opacity, its splat paint over what is below.
//! Holes, trees and (unless a generator gives it) foliage density are kept from the tile as it
//! was, since they are not part of any layer. The result depends only on the stack and the
//! files it names, so evaluating twice gives the same bytes, and hiding a layer then showing
//! it again gives back the tiles it had.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ackee_terrain::stack::{Delta, StackBlend, StackLayer, StackSource, load_delta, save_delta};
use ackee_terrain::{
    BiomeMap, CELL_RESOLUTION, MAX_LAYERS, TerrainAsset, TileData, VERTEX_RESOLUTION,
};
use rayon::prelude::*;

use crate::field::Field;
use crate::graph::{Graph, Images};
use crate::rules::{Ground, Rules};
use crate::spline::{Frame, Spline};

const N: usize = VERTEX_RESOLUTION as usize;

/// A tile mid-evaluation.
#[derive(Debug, Clone)]
pub struct Working {
    pub height: Field,
    /// Splat weights, eight a sample.
    pub splat: Vec<[f32; MAX_LAYERS]>,
    pub density: Option<Field>,
    /// Biome indices, from a generator's biome output.
    pub biome: Option<Field>,
}

impl Working {
    fn new(x: u32, z: u32) -> Self {
        let mut first = [0.0; MAX_LAYERS];
        first[0] = 1.0;
        Self {
            height: Field::new(
                (
                    i64::from(x * CELL_RESOLUTION),
                    i64::from(z * CELL_RESOLUTION),
                ),
                N,
                N,
                0.0,
            ),
            splat: vec![first; N * N],
            density: None,
            biome: None,
        }
    }

    /// Heights blended in at a weight per sample.
    fn blend(&mut self, mode: StackBlend, values: &Field, weight: impl Fn(usize) -> f32) {
        for (i, h) in self.height.data.iter_mut().enumerate() {
            let w = weight(i);
            if w > 0.0 {
                *h = mode.apply(*h, values.data[i], w);
            }
        }
    }

    /// A splat layer painted over what is below at a weight per sample.
    fn paint(&mut self, layer: usize, weight: impl Fn(usize) -> f32) {
        if layer >= MAX_LAYERS {
            return;
        }
        for (i, weights) in self.splat.iter_mut().enumerate() {
            let a = weight(i).clamp(0.0, 1.0);
            if a > 0.0 {
                weights.iter_mut().for_each(|w| *w *= 1.0 - a);
                weights[layer] += a;
            }
        }
    }

    /// Into tile data, keeping `keep`'s holes, trees and density.
    pub fn into_tile(self, keep: &TileData) -> TileData {
        let mut tile = keep.clone();
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let i = Delta::index(column, row);
                tile.set_height(column, row, crate::quantize(self.height.data[i]));
                tile.set_splat(column, row, quantize_weights(&self.splat[i]));
                if let Some(density) = &self.density
                    && column < CELL_RESOLUTION
                    && row < CELL_RESOLUTION
                {
                    tile.set_density(
                        column,
                        row,
                        (density.data[i].clamp(0.0, 1.0) * 255.0).round() as u8,
                    );
                }
            }
        }
        tile
    }
}

/// Weights as bytes summing to 255, the remainder going to the heaviest.
pub fn quantize_weights(weights: &[f32; MAX_LAYERS]) -> [u8; MAX_LAYERS] {
    let total: f32 = weights.iter().map(|w| w.max(0.0)).sum();
    if total <= 0.0 {
        let mut out = [0; MAX_LAYERS];
        out[0] = 255;
        return out;
    }
    let mut out = weights.map(|w| (w.max(0.0) / total * 255.0).floor() as u8);
    let used: u32 = out.iter().map(|&w| u32::from(w)).sum();
    let heaviest = (0..MAX_LAYERS)
        .max_by(|&a, &b| weights[a].total_cmp(&weights[b]).then(b.cmp(&a)))
        .expect("eight layers");
    out[heaviest] += (255 - used) as u8;
    out
}

/// A stack's sources, read once: graphs, splines, rules and stamp images by file name.
#[derive(Debug)]
pub struct StackContext {
    manifest: PathBuf,
    pub frame: Frame,
    /// Metres along X.
    pub world_size: f32,
    graphs: HashMap<String, Graph>,
    splines: HashMap<String, Spline>,
    rules: HashMap<String, Rules>,
    scatters: HashMap<String, crate::scatter::Scatter>,
    waters: HashMap<String, ackee_water::WaterBody>,
    images: Images,
    /// The terrain's biome map: as last written beside the manifest, then as rebuilds left it.
    pub biome: Option<BiomeMap>,
}

fn read(path: &Path) -> Result<String, String> {
    ackee_vfs::read_to_string(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))
}

impl StackContext {
    /// Reads every file the stack names, beside the manifest at `manifest`. `world_size` and
    /// `height_range` are the terrain's (its component's `world_size` and `height_scale`).
    pub fn load(
        manifest: &Path,
        stack: &[StackLayer],
        tiles: (u32, u32),
        world_size: f32,
        height_range: f32,
    ) -> Result<Self, String> {
        let dir = manifest.parent().unwrap_or(Path::new(""));
        let mut context = Self {
            manifest: manifest.to_owned(),
            frame: Frame {
                spacing: world_size / (tiles.0 * CELL_RESOLUTION) as f32,
                height_range,
            },
            world_size,
            graphs: HashMap::new(),
            splines: HashMap::new(),
            rules: HashMap::new(),
            scatters: HashMap::new(),
            waters: HashMap::new(),
            images: Images::new(),
            biome: BiomeMap::load(&ackee_terrain::biome_path(manifest)).ok(),
        };
        for layer in stack {
            match &layer.source {
                StackSource::Paint { .. } => {}
                StackSource::Generator { graph } => {
                    let parsed = Graph::parse(&read(&dir.join(graph))?)
                        .map_err(|e| format!("`{graph}`: {e}"))?;
                    if parsed.tiles != tiles {
                        return Err(format!(
                            "`{graph}` makes {:?} tiles; the terrain has {tiles:?}",
                            parsed.tiles
                        ));
                    }
                    context.images.extend(crate::stamp_images(&parsed, dir)?);
                    context.graphs.insert(graph.clone(), parsed);
                }
                StackSource::Spline { spline } => {
                    let parsed = Spline::parse(&read(&dir.join(spline))?)
                        .map_err(|e| format!("`{spline}`: {e}"))?;
                    context.splines.insert(spline.clone(), parsed);
                }
                StackSource::Rules { rules } => {
                    let parsed = Rules::parse(&read(&dir.join(rules))?)
                        .map_err(|e| format!("`{rules}`: {e}"))?;
                    context.rules.insert(rules.clone(), parsed);
                }
                StackSource::Water { body, .. } => {
                    let parsed = ackee_water::WaterBody::parse(&read(&dir.join(body))?)
                        .map_err(|e| format!("`{body}`: {e}"))?;
                    context.waters.insert(body.clone(), parsed);
                }
                StackSource::Scatter { scatter } => {
                    let parsed = crate::scatter::Scatter::parse(&read(&dir.join(scatter))?)
                        .map_err(|e| format!("`{scatter}`: {e}"))?;
                    context.scatters.insert(scatter.clone(), parsed);
                }
            }
        }
        Ok(context)
    }

    /// Replaces a spline (as the editor does while a control point is dragged).
    pub fn set_spline(&mut self, name: &str, spline: Spline) {
        self.splines.insert(name.to_owned(), spline);
    }

    /// Replaces a rule set.
    pub fn set_rules(&mut self, name: &str, rules: Rules) {
        self.rules.insert(name.to_owned(), rules);
    }

    pub fn spline(&self, name: &str) -> Option<&Spline> {
        self.splines.get(name)
    }

    /// One tile of the stack.
    pub fn evaluate_tile(&self, stack: &[StackLayer], x: u32, z: u32) -> Result<Working, String> {
        let mut tile = Working::new(x, z);
        for layer in stack.iter().filter(|l| l.visible && l.opacity > 0.0) {
            let opacity = layer.opacity.clamp(0.0, 1.0);
            match &layer.source {
                StackSource::Paint { .. } => {
                    let Some(hash) = layer.painted((x, z)) else {
                        continue;
                    };
                    let delta = load_delta(&self.manifest, hash)?;
                    let values = Field {
                        data: delta
                            .heights
                            .iter()
                            .map(|&h| if h.is_nan() { 0.0 } else { h })
                            .collect(),
                        ..tile.height.clone()
                    };
                    tile.blend(layer.blend, &values, |i| {
                        if delta.heights[i].is_nan() {
                            0.0
                        } else {
                            opacity
                        }
                    });
                    for (splat, weights) in &delta.splat {
                        tile.paint(usize::from(*splat), |i| {
                            let w = weights[i];
                            if w.is_nan() { 0.0 } else { w * opacity }
                        });
                    }
                }
                StackSource::Generator { graph } => {
                    let fields = self.graphs[graph].evaluate_tile(x, z, &self.images)?;
                    tile.blend(layer.blend, &fields.height, |_| opacity);
                    for (splat, mask) in &fields.splat {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                    if let Some(density) = fields.density {
                        tile.density = Some(density);
                    }
                    if let Some(biome) = fields.biome {
                        tile.biome = Some(biome);
                    }
                }
                StackSource::Spline { spline } => {
                    let fields = self.splines[spline].rasterize(&tile.height, self.frame);
                    tile.blend(layer.blend, &fields.height, |i| {
                        fields.weight.data[i] * opacity
                    });
                    if let Some((splat, mask)) = &fields.paint {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                }
                StackSource::Rules { rules } => {
                    let ground = Ground {
                        height: &tile.height,
                        spacing: self.frame.spacing,
                        height_range: self.frame.height_range,
                        biome: tile.biome.as_ref(),
                    };
                    let masks = self.rules[rules].masks(&ground);
                    for (splat, mask) in &masks {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                }
                // Applied to the whole terrain once its tiles are built.
                StackSource::Scatter { .. } => {}
                StackSource::Water { body, offset } => {
                    let water = &self.waters[body];
                    let s = self.frame.spacing;
                    let range = self.frame.height_range;
                    let mut bed = tile.height.same_shape(0.0);
                    let mut weight = tile.height.same_shape(0.0);
                    for row in 0..N {
                        for column in 0..N {
                            let gx = (tile.height.origin.0 + column as i64) as f32 * s - offset[0];
                            let gz = (tile.height.origin.1 + row as i64) as f32 * s - offset[2];
                            if let Some((y, w)) = water.carve(gx, gz) {
                                bed.set(column, row, (y + offset[1]) / range);
                                weight.set(column, row, w);
                            }
                        }
                    }
                    tile.blend(layer.blend, &bed, |i| weight.data[i] * opacity);
                }
            }
        }
        Ok(tile)
    }

    /// Rebuilds the tiles named (every tile for `None`) from the stack, then stitches and
    /// rehashes the terrain, updates the biome map where a generator gives one, and scatters
    /// the stack's scatter layers over the rebuilt tiles. Returns the tiles whose content
    /// changed.
    pub fn rebuild(
        &mut self,
        asset: &mut TerrainAsset,
        only: Option<&[(u32, u32)]>,
    ) -> Result<Vec<(u32, u32)>, String> {
        let stack = asset.manifest.stack.clone();
        let coords: Vec<(u32, u32)> = match only {
            Some(list) => list.to_vec(),
            None => asset.manifest.tile_coords().collect(),
        };
        let built: Vec<((u32, u32), Working)> = ackee_core::tasks::install(|| {
            coords
                .par_iter()
                .map(|&(x, z)| self.evaluate_tile(&stack, x, z).map(|t| ((x, z), t)))
                .collect::<Result<_, String>>()
        })?;
        let before: Vec<TileData> = asset
            .manifest
            .tile_coords()
            .map(|(x, z)| asset.tile(x, z).clone())
            .collect();
        let mut biomes = HashMap::new();
        for ((x, z), mut working) in built {
            if let Some(biome) = working.biome.take() {
                biomes.insert((x, z), biome);
            }
            let tile = working.into_tile(asset.tile(x, z));
            *asset.tile_mut(x, z) = tile;
        }
        crate::stitch(asset);
        if !biomes.is_empty() {
            let tiles = asset.manifest.tiles;
            let map = self
                .biome
                .get_or_insert_with(|| BiomeMap::new(tiles, crate::scatter::BIOME_STEP));
            let step = map.step;
            for z in 0..map.depth {
                for x in 0..map.width {
                    let (gx, gz) = (x * step, z * step);
                    let tx = (gx / CELL_RESOLUTION).min(tiles.0 - 1);
                    let tz = (gz / CELL_RESOLUTION).min(tiles.1 - 1);
                    if let Some(field) = biomes.get(&(tx, tz)) {
                        let v = field.get(
                            (gx - tx * CELL_RESOLUTION) as usize,
                            (gz - tz * CELL_RESOLUTION) as usize,
                        );
                        map.set(x, z, v.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
        }
        let tile_metres = self.frame.spacing * CELL_RESOLUTION as f32;
        for layer in stack.iter().filter(|l| l.visible) {
            if let StackSource::Scatter { scatter } = &layer.source {
                for &(x, z) in &coords {
                    let area = [
                        x as f32 * tile_metres,
                        z as f32 * tile_metres,
                        (x + 1) as f32 * tile_metres,
                        (z + 1) as f32 * tile_metres,
                    ];
                    crate::apply::apply_scatter(
                        &self.scatters[scatter],
                        asset,
                        self.frame,
                        self.biome.as_ref(),
                        &[],
                        Some(area),
                    )?;
                }
            }
        }
        asset.update_hashes();
        Ok(asset
            .manifest
            .tile_coords()
            .zip(before)
            .filter(|((x, z), old)| asset.tile(*x, *z) != old)
            .map(|(coords, _)| coords)
            .collect())
    }

    /// The props the stack's scatter layers place over the whole terrain (for the editor and
    /// the cook to put in the scene).
    pub fn props(&self, asset: &TerrainAsset) -> Result<Vec<crate::apply::Prop>, String> {
        let mut out = Vec::new();
        for layer in asset.manifest.stack.iter().filter(|l| l.visible) {
            if let StackSource::Scatter { scatter } = &layer.source {
                let mut copy = asset.clone();
                let placed = crate::apply::apply_scatter(
                    &self.scatters[scatter],
                    &mut copy,
                    self.frame,
                    self.biome.as_ref(),
                    &[],
                    None,
                )?;
                out.extend(placed.props);
            }
        }
        Ok(out)
    }
}

/// A stack of one paint layer holding the terrain as its tiles are now: how a terrain without
/// a stack becomes one, and what collapsing a stack leaves.
pub fn base_layer(manifest: &Path, asset: &TerrainAsset, name: &str) -> Result<StackLayer, String> {
    let mut layer = StackLayer::paint(name, StackBlend::Alpha);
    for (x, z) in asset.manifest.tile_coords() {
        let tile = asset.tile(x, z);
        let mut delta = Delta::default();
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let i = Delta::index(column, row);
                delta.heights[i] = f32::from(tile.height(column, row)) / 65535.0;
                let weights = tile.splat(column, row);
                for (splat, &w) in weights.iter().enumerate().skip(1) {
                    if w > 0 {
                        delta.splat_mut(splat as u8)[i] = f32::from(w) / 255.0;
                    }
                }
            }
        }
        // Layer 0 is what the others leave, so only layers 1 and up are painted; paint them
        // as fractions of what is left so the bytes come back.
        let mut left = vec![1.0f32; N * N];
        for (_, weights) in delta.splat.iter_mut().rev() {
            for (i, w) in weights.iter_mut().enumerate() {
                if w.is_nan() {
                    continue;
                }
                let share = *w;
                *w = if left[i] > 0.0 {
                    (share / left[i]).min(1.0)
                } else {
                    0.0
                };
                left[i] -= share;
            }
        }
        let hash =
            save_delta(manifest, &delta).map_err(|e| format!("cannot write a layer: {e}"))?;
        layer.set_painted((x, z), Some(hash));
    }
    Ok(layer)
}

/// Flattens the stack into one base layer holding what it evaluates to, as Unreal's
/// "collapse" does.
pub fn collapse(manifest: &Path, asset: &mut TerrainAsset) -> Result<(), String> {
    let layer = base_layer(manifest, asset, "Base")?;
    asset.manifest.stack = vec![layer];
    Ok(())
}

/// Folds a sculpted change into a paint layer: `before` and `after` are the tile's heights
/// either side of a stroke, and the difference is added to the layer's delta for that tile
/// (an Add layer gets the difference; any other the new heights where they changed). Writes
/// the new delta and points the layer at it.
pub fn record_stroke(
    manifest: &Path,
    layer: &mut StackLayer,
    tile: (u32, u32),
    before: &TileData,
    after: &TileData,
) -> Result<(), String> {
    let mut delta = match layer.painted(tile) {
        Some(hash) => load_delta(manifest, hash)?,
        None => Delta::default(),
    };
    let opacity = layer.opacity.max(1e-3);
    let mut changed = false;
    for row in 0..VERTEX_RESOLUTION {
        for column in 0..VERTEX_RESOLUTION {
            let (b, a) = (before.height(column, row), after.height(column, row));
            let i = Delta::index(column, row);
            if a != b {
                changed = true;
                let difference = (f32::from(a) - f32::from(b)) / 65535.0 / opacity;
                delta.heights[i] = match layer.blend {
                    StackBlend::Add => nan_zero(delta.heights[i]) + difference,
                    StackBlend::Subtract => nan_zero(delta.heights[i]) - difference,
                    _ => f32::from(a) / 65535.0,
                };
            }
            let (bw, aw) = (before.splat(column, row), after.splat(column, row));
            if aw != bw {
                changed = true;
                // A painted layer is the one that gained the most.
                let gained = (0..MAX_LAYERS)
                    .max_by_key(|&l| i32::from(aw[l]) - i32::from(bw[l]))
                    .expect("eight layers");
                if gained > 0 {
                    delta.splat_mut(gained as u8)[i] = f32::from(aw[gained]) / 255.0;
                }
            }
        }
    }
    if changed {
        let hash =
            save_delta(manifest, &delta).map_err(|e| format!("cannot write a layer: {e}"))?;
        layer.set_painted(tile, (!delta.is_empty()).then_some(hash));
    }
    Ok(())
}

fn nan_zero(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v }
}
