//! The lawn: one tile of heightfield, flat where the room stands and rising away from it.
//!
//! The island in `samples/terrain_assets` is 46 MB of tiles and cannot be copied into a
//! twelve-megabyte sample, and a terrain is streamed out of its own directory rather than
//! referenced across one, so the portrait grows a small slope of its own instead. One tile
//! (257 × 257 samples over 48 m) is three quarters of a megabyte, which is the whole reason
//! the ground is here: `Stroll` walks Ada up it with `set_foot_placement(true)` on, and a
//! plane would prove nothing.
//!
//! Neither layer has a texture. The ground is read at a few metres across a shallow depth of
//! field, so two flat colours are as much as the frame can tell apart, and they cost nothing.

use std::collections::BTreeMap;

use ackee_terrain::asset::TerrainAsset;
use ackee_terrain::manifest::TerrainLayer;
use ackee_terrain::tile::{CELL_RESOLUTION, VERTEX_RESOLUTION};

/// The manifest, at the asset root.
pub const MANIFEST: &str = "terrain/portrait.terrain.ron";
/// The one tile, in the directory the manifest's name implies.
const TILE: &str = "terrain/portrait_tiles/0_0.tile";

/// Metres along each side. The scene repeats it in `world_size`.
pub const WORLD_SIZE: f32 = 48.0;
/// Metres the highest possible sample stands at. The scene repeats it in `height_scale`.
pub const HEIGHT_SCALE: f32 = 4.0;

/// Where the flat ground ends and the slope starts, in metres along Z.
const BROW: f32 = -3.0;
/// How far the slope runs past the brow, in metres.
const RUN: f32 = 7.0;
/// How far the slope climbs, in metres.
const CLIMB: f32 = 2.20;

/// The manifest and the tile, by the path each takes inside the asset directory.
pub fn build() -> BTreeMap<String, Vec<u8>> {
    let layers = vec![
        TerrainLayer::new("stone").with_albedo([0.185, 0.180, 0.172]),
        TerrainLayer::new("lawn").with_albedo([0.118, 0.155, 0.078]),
    ];
    let mut asset = TerrainAsset::from_heights((1, 1), layers, |column, row| {
        let (x, z) = world_of(column, row);
        let metres = height(x, z).clamp(0.0, HEIGHT_SCALE);
        (metres / HEIGHT_SCALE * f32::from(u16::MAX)).round() as u16
    });
    {
        let tile = asset.tile_mut(0, 0);
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let (_, z) = world_of(column, row);
                // Stone under the room, grass over the slope, one metre of grass creeping over
                // the flagstones where the two meet.
                let grass = ((BROW + 0.5 - z) / 1.5).clamp(0.0, 1.0);
                let mut weights = [0u8; 8];
                weights[1] = (grass * 255.0).round() as u8;
                weights[0] = 255 - weights[1];
                tile.set_splat(column, row, weights);
            }
        }
    }
    asset.update_hashes();
    asset
        .check_seams()
        .expect("one tile has no seams to get wrong");
    let (low, high) = asset.tile(0, 0).height_range();
    println!(
        "lawn: one tile over {WORLD_SIZE} m, {:.2} m to {:.2} m",
        f32::from(low) / f32::from(u16::MAX) * HEIGHT_SCALE,
        f32::from(high) / f32::from(u16::MAX) * HEIGHT_SCALE,
    );

    BTreeMap::from([
        (MANIFEST.to_owned(), asset.manifest.to_ron().into_bytes()),
        (TILE.to_owned(), asset.tile(0, 0).encode()),
    ])
}

/// Where a sample of the grid is in the world, with the terrain's centre at the origin.
fn world_of(column: u32, row: u32) -> (f32, f32) {
    let step = WORLD_SIZE / CELL_RESOLUTION as f32;
    (
        column as f32 * step - WORLD_SIZE * 0.5,
        row as f32 * step - WORLD_SIZE * 0.5,
    )
}

/// The ground at a point: flat in front of the room, then a slope with a cross-fall and a
/// shallow ripple across it, so that a foot on it has something to find.
fn height(x: f32, z: f32) -> f32 {
    let along = ((BROW - z) / RUN).clamp(0.0, 1.0);
    let climb = CLIMB * along * along * (3.0 - 2.0 * along);
    let cross = 0.085 * (x * 0.42).sin() * along;
    let ripple = 0.035 * (x * 1.7).sin() * (z * 1.3).cos() * along;
    climb + cross + ripple
}
