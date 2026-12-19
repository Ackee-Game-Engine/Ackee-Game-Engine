//! Foliage: `*.foliage.ron` layers and where their instances grow.
//!
//! ```ron
//! (
//!     version: 1,
//!     lods: [
//!         (mesh: "foliage/grass.glb", distance: 30.0),
//!         (mesh: "foliage/grass_far.glb", distance: 60.0),
//!     ],
//!     density: 6.0,
//!     scale: (0.7, 1.3),
//!     slope: (0.0, 40.0),
//!     wind: (strength: 0.15, frequency: 0.8),
//! )
//! ```
//!
//! A terrain manifest names foliage in two ways:
//! - **Grass** (`grass`) is scattered over every cell whose foliage density is above zero,
//!   optionally only where a splat layer is painted. It is never stored: [`scatter_grass`]
//!   derives every instance from a hash of the tile, the cell and the grass layer, so every
//!   machine grows the same blades.
//! - **Trees** (`trees`) are painted: each tile stores its trees ([`TreeInstance`]), and
//!   [`place_trees`] stands them on the ground, and [`crate::felled`] lays them down. A tree
//!   layer with a `collider` gets a capsule per tree.

use std::path::Path;

use ackee_core::math::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::tile::{CELL_RESOLUTION, TileData, TreeInstance};
use crate::{TerrainError, TerrainLayout, TerrainQuery, TileSource};

/// The foliage file suffix.
pub const FOLIAGE_SUFFIX: &str = ".foliage.ron";
/// The foliage format version this build reads and writes.
pub const FOLIAGE_VERSION: u32 = 1;
/// Grass is generated and drawn in square patches of this many cells.
pub const PATCH_CELLS: u32 = 16;
/// Grass instances in one cell, at most.
pub const MAX_INSTANCES_PER_CELL: u32 = 64;

/// A kind of foliage: its meshes and how it grows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoliageLayer {
    pub version: u32,
    /// Meshes from nearest to farthest; each is drawn up to its `distance`, the last up to
    /// `cull_distance`. A glTF file's first primitive and its material.
    pub lods: Vec<FoliageLod>,
    /// Grass instances per square meter where the density map is full.
    #[serde(default = "one")]
    pub density: f32,
    /// Random uniform scale between the two.
    #[serde(default = "default_scale")]
    pub scale: (f32, f32),
    /// Random rotation around the up axis.
    #[serde(default = "yes")]
    pub random_yaw: bool,
    /// Random lean away from upright, up to this many degrees.
    #[serde(default)]
    pub max_tilt: f32,
    /// How much instances lean with the ground (0 upright, 1 along the ground's normal).
    #[serde(default)]
    pub align_to_ground: f32,
    /// Grows only where the ground's slope is between these, in degrees.
    #[serde(default = "default_slope")]
    pub slope: (f32, f32),
    /// Grows only between these heights above the terrain's base, in meters.
    #[serde(default)]
    pub height: Option<(f32, f32)>,
    /// Instances farther than this from the camera are not drawn.
    #[serde(default = "default_cull_distance")]
    pub cull_distance: f32,
    #[serde(default)]
    pub wind: FoliageWind,
    /// Whether instances cast shadows.
    #[serde(default)]
    pub shadows: bool,
    /// A capsule collider standing on each (painted) instance, scaled with it.
    #[serde(default)]
    pub collider: Option<FoliageCollider>,
    /// A global material parameter whose rgb multiplies the layer's colour (Phase 53e): name a
    /// seasonal tint here and the layer turns with the year.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint_parameter: Option<String>,
    /// Drawn as an octahedral impostor in the distance (Phase 51g): baked from the last level
    /// of detail when the layer loads, cross-faded with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<FoliageImpostor>,
    /// Drawn as virtual geometry where the device can (Phase 86d): the first level's model as a
    /// cluster DAG, every instance out to `cull_distance`, in place of the levels and the
    /// impostor, which a device without virtual geometry still draws. Measured faster than
    /// the levels and an impostor for a wood of palms (`docs/perf.md`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub virtual_geometry: bool,
    /// What knocks an instance down (see [`crate::felled`]): a body with more than this
    /// momentum fells it before they touch. `None`, and its collider stops everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fell: Option<FoliageFell>,
    /// How its leaves take the light; left out, the layer is shaded as any mesh is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf: Option<FoliageLeaf>,
}

/// How light goes through a layer's leaves, how its plants differ, and what they take from the
/// ground. Each is a share from 0 (not at all) to 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FoliageLeaf {
    /// How much of the sun behind a leaf comes through it.
    pub translucency: f32,
    /// How much the meshes' second UV set counts, whose x is the share of the sky a vertex sees:
    /// the inside of a crown is darker than its rim.
    pub occlusion: f32,
    /// How far plants differ from one another in brightness and hue.
    pub variation: f32,
    /// How much a plant takes of the terrain's `ground_map` colour where it stands.
    pub ground: f32,
}

/// How hard a painted tree is to knock down, at scale 1; the square of an instance's scale
/// multiplies both.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoliageFell {
    /// The momentum, in kg·m/s, a body has to bring: 60,000 is a 60 t tank at walking pace.
    pub momentum: f32,
    /// The momentum, in kg·m/s, a tree takes from the body that fells it: a tenth of
    /// `momentum` when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss: Option<f32>,
}

impl FoliageFell {
    /// The momentum a tree of this `scale` falls to.
    pub fn threshold(&self, scale: f32) -> f32 {
        self.momentum * scale * scale
    }

    /// The momentum a tree of this `scale` takes: never more than it falls to.
    pub fn taken(&self, scale: f32) -> f32 {
        self.loss
            .unwrap_or(self.momentum * 0.1)
            .clamp(0.0, self.momentum)
            * scale
            * scale
    }
}

/// A foliage layer's impostor: from `distance` out to the cull distance the layer is drawn as
/// one quad an instance, its last level of detail fading out over the `fade` metres after
/// `distance` as the impostor fades in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoliageImpostor {
    pub distance: f32,
    #[serde(default = "default_fade")]
    pub fade: f32,
    /// Views along each side of the atlas.
    #[serde(default = "default_frames")]
    pub frames: u32,
    /// Pixels along each side of a view.
    #[serde(default = "default_resolution")]
    pub resolution: u32,
    /// Which level of detail it is baked from, 0 the nearest; the last when left out. The last is
    /// the coarsest: a few large cards, whose picture is a blob. An impostor costs the same to
    /// draw whatever it was baked from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
}

fn default_fade() -> f32 {
    20.0
}

fn default_frames() -> u32 {
    8
}

fn default_resolution() -> u32 {
    128
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoliageLod {
    pub mesh: String,
    /// Drawn while nearer than this, in meters.
    pub distance: f32,
}

/// How foliage sways: tops move up to `strength` meters (per meter of height), `frequency`
/// times a second.
///
/// The direction is the world's, not the layer's: one wind blows across a whole scene, and
/// `strength` is what a layer scales it by -- a birch bends where a fir barely moves. The
/// meters are quoted at the reference wind speed (ten meters a second with no gust, which is
/// the wind a scene with no weather in it has), and a harder wind or a gust bends the layer
/// further without changing this number.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FoliageWind {
    pub strength: f32,
    pub frequency: f32,
}

impl Default for FoliageWind {
    fn default() -> Self {
        Self {
            strength: 0.0,
            frequency: 1.0,
        }
    }
}

/// A vertical capsule from the instance's base: `height` meters tall (at scale 1) including
/// its caps.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoliageCollider {
    pub radius: f32,
    pub height: f32,
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

fn default_scale() -> (f32, f32) {
    (1.0, 1.0)
}

fn default_slope() -> (f32, f32) {
    (0.0, 90.0)
}

fn default_cull_distance() -> f32 {
    80.0
}

impl FoliageLayer {
    /// A layer drawing one mesh with the defaults.
    pub fn new(mesh: impl Into<String>) -> Self {
        Self {
            version: FOLIAGE_VERSION,
            lods: vec![FoliageLod {
                mesh: mesh.into(),
                distance: default_cull_distance(),
            }],
            density: one(),
            scale: default_scale(),
            random_yaw: true,
            max_tilt: 0.0,
            align_to_ground: 0.0,
            slope: default_slope(),
            height: None,
            cull_distance: default_cull_distance(),
            wind: FoliageWind::default(),
            shadows: false,
            collider: None,
            tint_parameter: None,
            impostor: None,
            virtual_geometry: false,
            fell: None,
            leaf: None,
        }
    }

    pub fn load(path: &Path) -> Result<Self, TerrainError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| TerrainError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, TerrainError> {
        let layer: Self = ron::from_str(text).map_err(|e| TerrainError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        layer.validate().map_err(|message| TerrainError::Invalid {
            path: path.into(),
            message,
        })?;
        Ok(layer)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != FOLIAGE_VERSION {
            return Err(format!(
                "foliage version {} is not supported (expected {FOLIAGE_VERSION})",
                self.version
            ));
        }
        if self.lods.is_empty() {
            return Err("foliage needs at least one level of detail".into());
        }
        let mut previous = 0.0;
        for (i, lod) in self.lods.iter().enumerate() {
            if lod.mesh.trim().is_empty() {
                return Err(format!("level of detail {i} names no mesh"));
            }
            if !(lod.distance.is_finite() && lod.distance > previous) {
                return Err(format!(
                    "level of detail {i} ends at {} m; distances must grow",
                    lod.distance
                ));
            }
            previous = lod.distance;
        }
        let positive = |value: f32| value.is_finite() && value > 0.0;
        if !(self.density.is_finite() && self.density >= 0.0 && self.density <= 64.0) {
            return Err(format!(
                "density is 0 to 64 instances per square meter, not {}",
                self.density
            ));
        }
        if !(positive(self.scale.0) && positive(self.scale.1) && self.scale.0 <= self.scale.1) {
            return Err(format!(
                "scale ({}, {}) needs 0 < min <= max",
                self.scale.0, self.scale.1
            ));
        }
        if !(0.0..=90.0).contains(&self.max_tilt) || !(0.0..=1.0).contains(&self.align_to_ground) {
            return Err("max_tilt is 0 to 90 degrees and align_to_ground 0 to 1".into());
        }
        let (low, high) = self.slope;
        if !(0.0..=90.0).contains(&low) || !(0.0..=90.0).contains(&high) || low > high {
            return Err(format!(
                "slope ({low}, {high}) needs 0 <= min <= max <= 90 degrees"
            ));
        }
        if let Some((low, high)) = self.height
            && !(low.is_finite() && high.is_finite() && low <= high)
        {
            return Err(format!("height ({low}, {high}) needs min <= max"));
        }
        if let Some(leaf) = self.leaf
            && ![
                leaf.translucency,
                leaf.occlusion,
                leaf.variation,
                leaf.ground,
            ]
            .iter()
            .all(|share| (0.0..=1.0).contains(share))
        {
            return Err("a leaf's numbers are shares between 0 and 1".into());
        }
        if !positive(self.cull_distance) {
            return Err("cull_distance must be positive".into());
        }
        if let Some(impostor) = self.impostor
            && !(positive(impostor.distance)
                && impostor.fade.is_finite()
                && impostor.fade >= 0.0
                && impostor.frames >= 2
                && impostor.resolution >= 8
                && impostor
                    .level
                    .is_none_or(|level| (level as usize) < self.lods.len()))
        {
            return Err(
                "an impostor needs a positive distance, a fade of zero or more, two frames or more, eight pixels a frame or more and a level the layer has"
                    .into(),
            );
        }
        if !(self.wind.strength.is_finite()
            && self.wind.strength >= 0.0
            && self.wind.frequency.is_finite()
            && self.wind.frequency >= 0.0)
        {
            return Err("wind strength and frequency can't be negative".into());
        }
        if let Some(collider) = self.collider
            && !(positive(collider.radius) && collider.height >= 2.0 * collider.radius)
        {
            return Err(format!(
                "a collider needs a positive radius and a height of at least twice it, not ({}, {})",
                collider.radius, collider.height
            ));
        }
        if let Some(fell) = self.fell {
            let fine = |value: f32| value.is_finite() && value >= 0.0;
            if !(fine(fell.momentum) && fell.loss.is_none_or(fine)) {
                return Err("fell needs a momentum and a loss of zero or more".into());
            }
        }
        Ok(())
    }

    /// The mesh files the layer draws.
    pub fn mesh_files(&self) -> impl Iterator<Item = &str> {
        self.lods.iter().map(|lod| lod.mesh.as_str())
    }

    /// The level of detail to draw at `distance` from the camera, if any.
    pub fn lod_at(&self, distance: f32) -> Option<usize> {
        if distance > self.cull_distance {
            return None;
        }
        Some(
            self.lods
                .iter()
                .position(|lod| distance <= lod.distance)
                .unwrap_or(self.lods.len() - 1),
        )
    }
}

/// A grass layer in a terrain manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrassLayer {
    /// The `*.foliage.ron` file, relative to the asset directory.
    pub foliage: String,
    /// Grows only where this splat layer is painted, in proportion to its weight.
    #[serde(default)]
    pub layer: Option<String>,
}

/// One foliage instance in the terrain entity's space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageInstance {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: f32,
}

/// SplitMix64: a small, fast, well-mixed generator whose sequence depends only on the seed.
#[derive(Debug, Clone)]
struct Mix(u64);

impl Mix {
    fn new(parts: &[u64]) -> Self {
        let mut state = 0x243f_6a88_85a3_08d3u64;
        for &part in parts {
            state = split_mix(state ^ part);
        }
        Self(state)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        split_mix(self.0)
    }

    /// A float in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn split_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// One tile as a tile source, for queries on it alone.
struct OneTile<'a> {
    tiles: (u32, u32),
    at: (u32, u32),
    tile: &'a TileData,
}

impl TileSource for OneTile<'_> {
    fn tiles(&self) -> (u32, u32) {
        self.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
        ((x, z) == self.at).then_some(self.tile)
    }
}

/// Where an instance may stand: `None` over holes, off the tile or against the layer's rules;
/// otherwise its position, the ground normal and the splat weights there.
fn ground(
    query: &TerrainQuery<'_, OneTile<'_>>,
    layer: &FoliageLayer,
    x: f32,
    z: f32,
) -> Option<(Vec3, Vec3)> {
    let height = query.height_at(x, z)?;
    let normal = query.normal_at(x, z)?;
    let slope = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
    if slope < layer.slope.0 || slope > layer.slope.1 {
        return None;
    }
    if let Some((low, high)) = layer.height
        && !(low..=high).contains(&height)
    {
        return None;
    }
    Some((Vec3::new(x, height, z), normal))
}

fn orient(layer: &FoliageLayer, normal: Vec3, yaw: f32, mix: &mut Mix) -> Quat {
    let spin = Quat::from_rotation_y(yaw);
    let tilt = if layer.max_tilt > 0.0 {
        let direction = mix.unit() * std::f32::consts::TAU;
        let angle = mix.unit() * layer.max_tilt.to_radians();
        Quat::from_axis_angle(Vec3::new(direction.cos(), 0.0, direction.sin()), angle)
    } else {
        Quat::IDENTITY
    };
    let lean = Quat::IDENTITY.slerp(
        Quat::from_rotation_arc(Vec3::Y, normal),
        layer.align_to_ground,
    );
    lean * tilt * spin
}

/// Appends the grass instances of patch `patch` (in patches from the tile's −X−Z corner) of
/// tile `tile`, for grass layer number `grass` of the manifest, drawing `layer`, and growing only
/// on `splat_layer` when set. Instances are in the terrain entity's space.
#[allow(clippy::too_many_arguments)]
pub fn scatter_grass(
    layout: &TerrainLayout,
    tile_data: &TileData,
    tile: (u32, u32),
    patch: (u32, u32),
    grass: usize,
    layer: &FoliageLayer,
    splat_layer: Option<usize>,
    out: &mut Vec<FoliageInstance>,
) {
    let source = OneTile {
        tiles: layout.tiles,
        at: tile,
        tile: tile_data,
    };
    let query = TerrainQuery::new(*layout, &source);
    let cell_size = layout.cell_size();
    let per_cell = layer.density * cell_size * cell_size;
    let [min_x, min_z] = layout.tile_min(tile.0, tile.1);
    let first = (patch.0 * PATCH_CELLS, patch.1 * PATCH_CELLS);
    for row in first.1..(first.1 + PATCH_CELLS).min(CELL_RESOLUTION) {
        for column in first.0..(first.0 + PATCH_CELLS).min(CELL_RESOLUTION) {
            let density = tile_data.density(column, row);
            if density == 0 || tile_data.is_hole(column, row) {
                continue;
            }
            let mut mix = Mix::new(&[
                u64::from(tile.0),
                u64::from(tile.1),
                u64::from(column),
                u64::from(row),
                grass as u64,
            ]);
            let mut expected = per_cell * f32::from(density) / 255.0;
            if let Some(splat) = splat_layer {
                let x = min_x + (column as f32 + 0.5) * cell_size;
                let z = min_z + (row as f32 + 0.5) * cell_size;
                expected *= query
                    .layer_weights_at(x, z)
                    .map_or(0.0, |weights| weights[splat]);
            }
            let whole = expected.floor();
            let count = (whole as u32 + u32::from(mix.unit() < expected - whole))
                .min(MAX_INSTANCES_PER_CELL);
            for _ in 0..count {
                let x = min_x + (column as f32 + mix.unit()) * cell_size;
                let z = min_z + (row as f32 + mix.unit()) * cell_size;
                let yaw = if layer.random_yaw {
                    mix.unit() * std::f32::consts::TAU
                } else {
                    0.0
                };
                let scale = layer.scale.0 + (layer.scale.1 - layer.scale.0) * mix.unit();
                // Draw the orientation's numbers even when the instance is rejected, so one
                // instance's rules don't shift the next one's.
                let rotation_seed = mix.next();
                let Some((position, normal)) = ground(&query, layer, x, z) else {
                    continue;
                };
                let rotation = orient(layer, normal, yaw, &mut Mix(rotation_seed));
                out.push(FoliageInstance {
                    position,
                    rotation,
                    scale,
                });
            }
        }
    }
}

/// The instances of a tile's painted trees of tree layer `index` (drawing `layer`), standing
/// on the ground. Trees over holes or off the layer's rules are left out.
pub fn place_trees(
    layout: &TerrainLayout,
    tile_data: &TileData,
    tile: (u32, u32),
    index: usize,
    layer: &FoliageLayer,
    out: &mut Vec<FoliageInstance>,
) {
    for (i, tree) in tile_data.trees().iter().enumerate() {
        if usize::from(tree.layer) == index {
            out.extend(place_tree(layout, tile_data, tile, i as u32, layer));
        }
    }
}

/// Tree `index` of a tile's own list (drawing `layer`), standing on the ground: `None` where
/// there is no such tree, over a hole or off the layer's rules.
pub fn place_tree(
    layout: &TerrainLayout,
    tile_data: &TileData,
    tile: (u32, u32),
    index: u32,
    layer: &FoliageLayer,
) -> Option<FoliageInstance> {
    let TreeInstance {
        column,
        row,
        yaw,
        scale,
        ..
    } = *tile_data.trees().get(index as usize)?;
    let source = OneTile {
        tiles: layout.tiles,
        at: tile,
        tile: tile_data,
    };
    let query = TerrainQuery::new(*layout, &source);
    let cell_size = layout.cell_size();
    let [min_x, min_z] = layout.tile_min(tile.0, tile.1);
    // Just inside the tile, so trees on its far edge still find its ground.
    let limit = CELL_RESOLUTION as f32 - 1e-3;
    let x = min_x + column.min(limit) * cell_size;
    let z = min_z + row.min(limit) * cell_size;
    let (position, normal) = ground(&query, layer, x, z)?;
    let mut mix = Mix::new(&[u64::from(tile.0), u64::from(tile.1), u64::from(index)]);
    Some(FoliageInstance {
        position,
        rotation: orient(layer, normal, yaw, &mut mix),
        scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_parse_validate_and_pick_lods() {
        let text = r#"(
            version: 1,
            lods: [(mesh: "a.glb", distance: 20.0), (mesh: "b.glb", distance: 50.0)],
            density: 4.0,
            cull_distance: 70.0,
            wind: (strength: 0.2),
            collider: Some((radius: 0.3, height: 6.0)),
            leaf: Some((translucency: 0.6, ground: 0.5)),
        )"#;
        let layer = FoliageLayer::parse(text, Path::new("g.foliage.ron")).unwrap();
        assert_eq!(
            layer.leaf,
            Some(FoliageLeaf {
                translucency: 0.6,
                ground: 0.5,
                ..Default::default()
            })
        );
        assert_eq!(layer.mesh_files().collect::<Vec<_>>(), ["a.glb", "b.glb"]);
        assert_eq!(layer.wind.frequency, 1.0);
        assert_eq!(layer.lod_at(5.0), Some(0));
        assert_eq!(layer.lod_at(20.5), Some(1));
        assert_eq!(layer.lod_at(60.0), Some(1));
        assert_eq!(layer.lod_at(70.5), None);

        let error = |text: &str| {
            FoliageLayer::parse(text, Path::new("bad.foliage.ron"))
                .unwrap_err()
                .to_string()
        };
        assert!(error("(version: 2, lods: [])").contains("version 2"));
        assert!(error("(version: 1, lods: [])").contains("at least one"));
        assert!(
            error(
                r#"(version: 1, lods: [(mesh: "a", distance: 5.0), (mesh: "b", distance: 5.0)])"#
            )
            .contains("distances must grow")
        );
        assert!(
            error(r#"(version: 1, lods: [(mesh: "a", distance: 5.0)], scale: (2.0, 1.0))"#)
                .contains("min <= max")
        );
        assert!(
            error(
                r#"(version: 1, lods: [(mesh: "a", distance: 5.0)], leaf: Some((occlusion: 2.0)))"#
            )
            .contains("leaf")
        );
        assert!(
            error(r#"(version: 1, lods: [(mesh: "a", distance: 5.0)], slope: (50.0, 10.0))"#)
                .contains("slope")
        );
        assert!(
            error(r#"(version: 1, lods: [(mesh: "a", distance: 5.0)], collider: Some((radius: 1.0, height: 1.0)))"#)
                .contains("twice")
        );
        assert!(
            error(r#"(version: 1, lods: [(mesh: "a", distance: 5.0)], extra: 1)"#)
                .contains("extra")
        );
    }

    fn layout() -> TerrainLayout {
        TerrainLayout {
            tiles: (2, 1),
            world_size: 128.0,
            height_scale: 20.0,
        }
    }

    #[test]
    fn grass_is_the_same_every_time_and_follows_density_and_rules() {
        let mut tile = TileData::flat(10000);
        for row in 0..PATCH_CELLS {
            for column in 0..PATCH_CELLS {
                tile.set_density(column, row, if column < 8 { 255 } else { 64 });
            }
        }
        tile.set_hole(3, 3, true);
        let mut layer = FoliageLayer::new("grass.glb");
        layer.density = 64.0;
        let mut first = Vec::new();
        scatter_grass(
            &layout(),
            &tile,
            (1, 0),
            (0, 0),
            0,
            &layer,
            None,
            &mut first,
        );
        let mut again = Vec::new();
        scatter_grass(
            &layout(),
            &tile,
            (1, 0),
            (0, 0),
            0,
            &layer,
            None,
            &mut again,
        );
        assert_eq!(first, again);
        // 0.25 m cells: 64 per m² is 4 per full cell and about 1 per quarter-density cell.
        let (full, quarter): (Vec<&FoliageInstance>, Vec<&FoliageInstance>) =
            first.iter().partition(|i| i.position.x < 2.0);
        let hole = first.iter().filter(|i| {
            (0.75..1.0).contains(&i.position.x)
                && (-32.0 + 0.75..-32.0 + 1.0).contains(&i.position.z)
        });
        assert_eq!(hole.count(), 0, "nothing grows in a hole");
        assert_eq!(full.len(), 4 * 8 * 16 - 4);
        assert!((128..=136).contains(&quarter.len()), "{}", quarter.len());
        let ground = 10000.0 / 65535.0 * 20.0;
        assert!(first.iter().all(|i| (i.position.y - ground).abs() < 1e-3));
        assert!(
            first
                .iter()
                .all(|i| i.position.x >= 0.0 && i.position.x < 4.0)
        );

        // Another grass layer grows elsewhere in the same cells; a different tile, elsewhere.
        let mut other = Vec::new();
        scatter_grass(
            &layout(),
            &tile,
            (1, 0),
            (0, 0),
            1,
            &layer,
            None,
            &mut other,
        );
        assert_ne!(first[0].position, other[0].position);

        // Only on steep enough ground.
        layer.slope = (10.0, 90.0);
        let mut steep = Vec::new();
        scatter_grass(
            &layout(),
            &tile,
            (1, 0),
            (0, 0),
            0,
            &layer,
            None,
            &mut steep,
        );
        assert!(steep.is_empty(), "flat ground has no slope");

        // Only where splat layer 1 is painted.
        layer.slope = (0.0, 90.0);
        let mut painted = Vec::new();
        scatter_grass(
            &layout(),
            &tile,
            (1, 0),
            (0, 0),
            0,
            &layer,
            Some(1),
            &mut painted,
        );
        assert!(painted.is_empty(), "layer 1 isn't painted");
    }

    #[test]
    fn trees_stand_on_the_ground_with_their_rotation_and_scale() {
        let mut tile = TileData::flat(0);
        for column in 0..=256 {
            for row in 0..=256 {
                tile.set_height(column, row, (column * 100) as u16);
            }
        }
        tile.set_trees(vec![
            TreeInstance {
                column: 10.5,
                row: 20.0,
                yaw: 1.0,
                scale: 2.0,
                layer: 0,
            },
            TreeInstance {
                column: 30.0,
                row: 30.0,
                yaw: 0.0,
                scale: 1.0,
                layer: 1,
            },
        ]);
        let layer = FoliageLayer::new("tree.glb");
        let mut out = Vec::new();
        place_trees(&layout(), &tile, (0, 0), 0, &layer, &mut out);
        assert_eq!(out.len(), 1);
        let tree = out[0];
        let cell = 64.0 / 256.0;
        assert!((tree.position.x - (-64.0 + 10.5 * cell)).abs() < 1e-4);
        assert!((tree.position.z - (-32.0 + 20.0 * cell)).abs() < 1e-4);
        let expected_height = 10.5 * 100.0 / 65535.0 * 20.0;
        assert!(
            (tree.position.y - expected_height).abs() < 1e-3,
            "{}",
            tree.position.y
        );
        assert_eq!(tree.scale, 2.0);
        assert!(tree.rotation.abs_diff_eq(Quat::from_rotation_y(1.0), 1e-5));
    }
}
