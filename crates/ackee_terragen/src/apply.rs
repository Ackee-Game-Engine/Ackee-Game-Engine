//! Scattering and biomes written into a terrain (Phase 51e).

use ackee_terrain::{BiomeMap, CELL_RESOLUTION, MAX_TREES, TerrainAsset, TreeInstance};

use crate::field::Field;
use crate::scatter::{BIOME_STEP, GroundSample, Obstacle, Place, Point, Scatter};
use crate::spline::Frame;

/// A terrain as the scatter sees it.
#[derive(Debug)]
pub struct AssetGround<'a> {
    pub asset: &'a TerrainAsset,
    pub frame: Frame,
    pub biome: Option<&'a BiomeMap>,
}

impl AssetGround<'_> {
    /// The normalized height at a point of the whole grid, in samples (bilinear).
    fn sample(&self, gx: f32, gz: f32) -> f32 {
        let (tiles_x, tiles_z) = self.asset.manifest.tiles;
        let max_x = (tiles_x * CELL_RESOLUTION) as f32;
        let max_z = (tiles_z * CELL_RESOLUTION) as f32;
        let (gx, gz) = (gx.clamp(0.0, max_x), gz.clamp(0.0, max_z));
        let vertex = |x: u32, z: u32| {
            let tx = (x / CELL_RESOLUTION).min(tiles_x - 1);
            let tz = (z / CELL_RESOLUTION).min(tiles_z - 1);
            f32::from(
                self.asset
                    .tile(tx, tz)
                    .height(x - tx * CELL_RESOLUTION, z - tz * CELL_RESOLUTION),
            ) / 65535.0
        };
        let (x0, z0) = (gx.floor() as u32, gz.floor() as u32);
        let (x1, z1) = ((x0 + 1).min(max_x as u32), (z0 + 1).min(max_z as u32));
        let (fx, fz) = (gx - x0 as f32, gz - z0 as f32);
        let top = vertex(x0, z0) + (vertex(x1, z0) - vertex(x0, z0)) * fx;
        let bottom = vertex(x0, z1) + (vertex(x1, z1) - vertex(x0, z1)) * fx;
        top + (bottom - top) * fz
    }

    /// Height in metres above the terrain's base at a point in metres.
    pub fn metres(&self, x: f32, z: f32) -> f32 {
        self.height(x, z) * self.frame.height_range
    }
}

impl GroundSample for AssetGround<'_> {
    fn height(&self, x: f32, z: f32) -> f32 {
        self.sample(x / self.frame.spacing, z / self.frame.spacing)
    }

    fn height_range(&self) -> f32 {
        self.frame.height_range
    }

    fn slope(&self, x: f32, z: f32) -> f32 {
        let s = self.frame.spacing;
        let r = self.frame.height_range;
        let gx = (self.height(x + s, z) - self.height(x - s, z)) * r / (2.0 * s);
        let gz = (self.height(x, z + s) - self.height(x, z - s)) * r / (2.0 * s);
        crate::math::atan((gx * gx + gz * gz).sqrt()).to_degrees()
    }

    fn biome(&self, x: f32, z: f32) -> Option<u8> {
        let s = self.frame.spacing;
        self.biome.map(|map| map.at_sample(x / s, z / s))
    }

    fn splat(&self, layer: usize, x: f32, z: f32) -> f32 {
        let s = self.frame.spacing;
        let (gx, gz) = (
            (x / s).round().max(0.0) as u32,
            (z / s).round().max(0.0) as u32,
        );
        let (tiles_x, tiles_z) = self.asset.manifest.tiles;
        let tx = (gx / CELL_RESOLUTION).min(tiles_x - 1);
        let tz = (gz / CELL_RESOLUTION).min(tiles_z - 1);
        let (column, row) = (
            (gx - tx * CELL_RESOLUTION).min(CELL_RESOLUTION),
            (gz - tz * CELL_RESOLUTION).min(CELL_RESOLUTION),
        );
        let weights = self.asset.tile(tx, tz).splat(column, row);
        weights.get(layer).map_or(0.0, |&w| f32::from(w) / 255.0)
    }
}

/// A prop a scatter placed: what, and where in the terrain's space (metres from its −X −Z
/// corner, `y` above its base).
#[derive(Debug, Clone, PartialEq)]
pub struct Prop {
    pub prefab: String,
    pub position: [f32; 3],
    pub yaw: f32,
    pub tilt: (f32, f32),
    pub scale: f32,
    /// Its layer's impostor, where the layer has one (Phase 51g).
    pub impostor: Option<ackee_scene::render_extras::ImpostorDesc>,
}

/// What [`apply_scatter`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scattered {
    pub trees: usize,
    pub props: Vec<Prop>,
    /// Layers left for the game to grow (marked `runtime`). Their points are not made here:
    /// tiles are written without them (ADR 0088).
    pub runtime: usize,
}

/// Scatters over `area` (metres; the whole terrain for `None`): the tiles' trees from the
/// scatter's tree layers there are replaced, other trees are kept, and the props are returned.
pub fn apply_scatter(
    scatter: &Scatter,
    asset: &mut TerrainAsset,
    frame: Frame,
    biome: Option<&BiomeMap>,
    obstacles: &[Obstacle],
    area: Option<[f32; 4]>,
) -> Result<Scattered, String> {
    let (tiles_x, tiles_z) = asset.manifest.tiles;
    let tile_metres = frame.spacing * CELL_RESOLUTION as f32;
    let whole = [
        0.0,
        0.0,
        tiles_x as f32 * tile_metres,
        tiles_z as f32 * tile_metres,
    ];
    let area = area.unwrap_or(whole);
    let points: Vec<Point> = {
        let ground = AssetGround {
            asset,
            frame,
            biome,
        };
        scatter.points_in(area, &ground, obstacles, false)
    };
    let tree_layers: Vec<u8> = scatter
        .layers
        .iter()
        .filter(|l| !l.runtime)
        .filter_map(|l| match l.place {
            Place::Tree(index) => Some(index),
            Place::Prefab(_) => None,
        })
        .collect();
    let mut out = Scattered {
        runtime: scatter.layers.iter().filter(|l| l.runtime).count(),
        ..Default::default()
    };
    let mut by_tile: std::collections::BTreeMap<(u32, u32), Vec<TreeInstance>> = Default::default();
    let mut props = Vec::new();
    for p in &points {
        match &scatter.layers[p.layer].place {
            Place::Tree(index) => {
                let tx = ((p.x / tile_metres) as u32).min(tiles_x - 1);
                let tz = ((p.z / tile_metres) as u32).min(tiles_z - 1);
                by_tile.entry((tx, tz)).or_default().push(TreeInstance {
                    column: p.x / frame.spacing - (tx * CELL_RESOLUTION) as f32,
                    row: p.z / frame.spacing - (tz * CELL_RESOLUTION) as f32,
                    yaw: p.yaw,
                    scale: p.scale,
                    layer: *index,
                });
            }
            Place::Prefab(prefab) => {
                props.push((prefab.clone(), scatter.layers[p.layer].impostor, *p))
            }
        }
    }
    {
        let ground = AssetGround {
            asset,
            frame,
            biome,
        };
        out.props = props
            .into_iter()
            .map(|(prefab, impostor, p)| Prop {
                prefab,
                position: [p.x, ground.metres(p.x, p.z), p.z],
                yaw: p.yaw,
                tilt: p.tilt,
                scale: p.scale,
                impostor,
            })
            .collect();
    }
    let in_area = |tx: u32, tz: u32, t: &TreeInstance| {
        let x = (tx * CELL_RESOLUTION) as f32 * frame.spacing + t.column * frame.spacing;
        let z = (tz * CELL_RESOLUTION) as f32 * frame.spacing + t.row * frame.spacing;
        x >= area[0] && x < area[2] && z >= area[1] && z < area[3]
    };
    for (tx, tz) in asset.manifest.tile_coords().collect::<Vec<_>>() {
        let tile = asset.tile(tx, tz);
        let mut trees: Vec<TreeInstance> = tile
            .trees()
            .iter()
            .filter(|t| !(tree_layers.contains(&t.layer) && in_area(tx, tz, t)))
            .copied()
            .collect();
        let added = by_tile.remove(&(tx, tz)).unwrap_or_default();
        out.trees += added.len();
        trees.extend(added);
        if trees.len() > MAX_TREES {
            return Err(format!(
                "tile ({tx}, {tz}) would hold {} trees; a tile holds {MAX_TREES}",
                trees.len()
            ));
        }
        if trees.as_slice() != asset.tile(tx, tz).trees() {
            asset.tile_mut(tx, tz).set_trees(trees);
        }
    }
    asset.update_hashes();
    Ok(out)
}

/// A biome map from a field of biome indices over the whole grid (one sample per height
/// sample), keeping every [`BIOME_STEP`]th.
pub fn biome_map(tiles: (u32, u32), index: impl Fn(u32, u32) -> f32) -> BiomeMap {
    let mut map = BiomeMap::new(tiles, BIOME_STEP);
    for z in 0..map.depth {
        for x in 0..map.width {
            map.set(
                x,
                z,
                index(x * BIOME_STEP, z * BIOME_STEP)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            );
        }
    }
    map
}

/// The biome map a generator graph's `biome` output gives, from tiles it evaluated.
pub fn biome_map_from_tiles(
    tiles: (u32, u32),
    fields: &std::collections::HashMap<(u32, u32), Field>,
) -> BiomeMap {
    biome_map(tiles, |gx, gz| {
        let tx = (gx / CELL_RESOLUTION).min(tiles.0 - 1);
        let tz = (gz / CELL_RESOLUTION).min(tiles.1 - 1);
        fields.get(&(tx, tz)).map_or(0.0, |f| {
            f.get(
                (gx - tx * CELL_RESOLUTION) as usize,
                (gz - tz * CELL_RESOLUTION) as usize,
            )
        })
    })
}
