//! The seasons island: a 2 × 2-tile heightfield 512 m across, its splat layers, the grass
//! density map and the reeds painted along the shore.
//!
//! Small on purpose. The scene is a hut, a pier and a walk between them under a day that runs
//! at sixty times, so the ground has to be a shore and a rise behind it and nothing more —
//! four tiles are three megabytes, and the sky-exposure map the cook bakes over it is a quarter
//! of a million cells rather than four million.
//!
//! Everything is a function of the vertex's place in the whole grid, so tiles that share an
//! edge get the same heights and weights and the seams check passes. The noise is an
//! integer-hashed value noise (SplitMix64), so the island is the same on every machine — which
//! matters twice over: the parity run compares C++ and Rust frame by frame, and the terrain's
//! content hash is part of the network handshake.

use ackee_terrain::foliage::GrassLayer;
use ackee_terrain::tile::{CELL_RESOLUTION, MAX_LAYERS, TreeInstance, VERTEX_RESOLUTION};
use ackee_terrain::{TerrainAsset, TerrainLayer};

/// Tiles across and deep: 2 × 2 tiles of 256 m.
pub const TILES: (u32, u32) = (2, 2);
/// Metres along X, and so along Z.
pub const WORLD_SIZE: f32 = 512.0;
/// Metres between the terrain's base (height 0) and its highest sample.
pub const HEIGHT_SCALE: f32 = 40.0;
/// The water surface, in metres above the terrain's base. The level puts the sea plane here.
pub const SEA_LEVEL: f32 = 5.0;
/// How far the shore is from the middle, before the shoreline noise moves it.
const SHORE: f32 = 150.0;
/// Metres the shoreline wanders in and out. Gentler than the terrain sample's island, because
/// the pier is placed by hand against this curve and a shore that wandered fifty metres would
/// leave it in a field.
const WOBBLE: f32 = 16.0;

/// Vertices along one side of the whole grid.
const VERTICES: u32 = TILES.0 * CELL_RESOLUTION + 1;
/// Metres between neighbouring vertices: two, at this size.
const STEP: f32 = WORLD_SIZE / (VERTICES - 1) as f32;

/// The splat layers, in weight order. Gameplay tells surfaces apart by these names, so the
/// footstep sounds follow them.
pub const LAYER_NAMES: [&str; 3] = ["sand", "grass", "rock"];

/// The island's terrain, ready to save.
pub fn island() -> TerrainAsset {
    let layers = vec![
        layer("sand", [1.0, 0.98, 0.92], 6.0),
        layer("grass", [0.92, 1.0, 0.9], 5.0),
        layer("rock", [0.95, 0.96, 1.0], 8.0),
    ];
    let mut terrain = TerrainAsset::from_heights(TILES, layers, sample);

    for (tx, tz) in terrain.manifest.tile_coords().collect::<Vec<_>>() {
        let tile = terrain.tile_mut(tx, tz);
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let (x, z) = vertex(tx, tz, column, row);
                tile.set_splat(column, row, splat(x, z));
            }
        }
        // The density map has a byte per cell, taken at the cell's middle.
        for row in 0..CELL_RESOLUTION {
            for column in 0..CELL_RESOLUTION {
                let (x, z) = vertex(tx, tz, column, row);
                tile.set_density(column, row, density(x + STEP * 0.5, z + STEP * 0.5));
            }
        }
        tile.set_trees(Vec::<TreeInstance>::new());
    }

    // Two scattered layers, both from the density map: grass wherever grass is painted, and
    // reeds in the band of sand above the waterline. The reeds are a `layer` of their own so
    // that the shore reads as a shore rather than as a lawn that stops.
    terrain.manifest.grass = vec![
        GrassLayer {
            foliage: "foliage/grass.foliage.ron".into(),
            layer: Some("grass".into()),
        },
        GrassLayer {
            foliage: "foliage/reeds.foliage.ron".into(),
            layer: Some("sand".into()),
        },
    ];
    terrain.update_hashes();
    terrain
}

fn layer(name: &str, albedo: [f32; 3], size: f32) -> TerrainLayer {
    let mut layer = TerrainLayer::new(name).with_albedo(albedo);
    layer.albedo_texture = Some(format!("textures/{name}.png"));
    layer.size = size;
    layer.roughness = if name == "rock" { 0.85 } else { 1.0 };
    layer
}

/// The world position of one vertex of one tile, in the terrain's own space (the middle of the
/// grid is the origin).
fn vertex(tx: u32, tz: u32, column: u32, row: u32) -> (f32, f32) {
    let x = (tx * CELL_RESOLUTION + column) as f32 * STEP - WORLD_SIZE * 0.5;
    let z = (tz * CELL_RESOLUTION + row) as f32 * STEP - WORLD_SIZE * 0.5;
    (x, z)
}

/// The height sample of a vertex of the whole grid.
fn sample(gx: u32, gz: u32) -> u16 {
    let x = gx as f32 * STEP - WORLD_SIZE * 0.5;
    let z = gz as f32 * STEP - WORLD_SIZE * 0.5;
    let height = (height_at(x, z) / HEIGHT_SCALE).clamp(0.0, 1.0);
    (height * f32::from(u16::MAX)).round() as u16
}

/// Metres above the terrain's base at a point in the terrain's space.
///
/// A sea bed a few metres under the water rises through a beach into one low hill, with the
/// shoreline pushed in and out by its own noise so the island isn't a circle.
pub fn height_at(x: f32, z: f32) -> f32 {
    let radius = (x * x + z * z).sqrt();
    let wobble = WOBBLE * (fbm(x * 0.004, z * 0.004, 3) - 0.5) * 2.0;
    // −1 out at sea, 0 about where the beach is, 1 in the middle of the island.
    let inland = ((SHORE + wobble - radius) / SHORE).clamp(-1.0, 1.0);
    let hills = fbm(x * 0.010, z * 0.010, 4);
    let detail = fbm(x * 0.05, z * 0.05, 3) - 0.5;
    let land = smoothstep(0.0, 0.7, inland);
    (SEA_LEVEL - 2.6)
        + 5.2 * smoothstep(-0.22, 0.07, inland)
        + 19.0 * land.powf(1.5) * (0.45 + 0.55 * hills)
        + 1.1 * land * detail
}

/// The ground's slope in degrees, from the heights a vertex apart.
fn slope_at(x: f32, z: f32) -> f32 {
    let dx = (height_at(x + STEP, z) - height_at(x - STEP, z)) / (2.0 * STEP);
    let dz = (height_at(x, z + STEP) - height_at(x, z - STEP)) / (2.0 * STEP);
    (dx * dx + dz * dz).sqrt().atan().to_degrees()
}

/// The splat weights at a point: sand along the water, grass on the gentle ground above it and
/// rock where it steepens or tops out.
fn splat(x: f32, z: f32) -> [u8; MAX_LAYERS] {
    let height = height_at(x, z);
    let slope = slope_at(x, z);
    let patch = fbm(x * 0.06, z * 0.06, 2);

    let sand = smoothstep(SEA_LEVEL + 3.2, SEA_LEVEL - 1.5, height);
    let rock = smoothstep(21.0, 32.0, slope).max(smoothstep(21.0, 27.0, height));
    let grass = (1.0 - sand.max(rock)).max(0.0) * (0.75 + 0.5 * patch);

    let weights = [sand, grass, rock];
    let total = weights.iter().sum::<f32>().max(1e-4);
    let mut out = [0u8; MAX_LAYERS];
    for (index, weight) in weights.iter().enumerate() {
        out[index] = (weight / total * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    // Rounding leaves the weights a byte or two over or short; the biggest layer takes the
    // difference, so they add up to 255 the way painted terrain does.
    let biggest = (0..LAYER_NAMES.len()).max_by_key(|&i| out[i]).unwrap_or(0);
    let sum: i32 = out.iter().map(|&w| i32::from(w)).sum();
    out[biggest] = (i32::from(out[biggest]) + 255 - sum).clamp(0, 255) as u8;
    out
}

/// How much grows in a cell: the scatter is thickest where its own layer is painted thickest,
/// and nothing grows under the water or on the steep ground.
fn density(x: f32, z: f32) -> u8 {
    let height = height_at(x, z);
    if height < SEA_LEVEL + 0.4 || slope_at(x, z) > 30.0 {
        return 0;
    }
    let thinning = 0.55 + 0.45 * fbm(x * 0.03, z * 0.03, 3);
    (thinning * 255.0).clamp(0.0, 255.0) as u8
}

/// Prints a map of the island and the ground along the walk, for placing the level's entities
/// by hand (`--survey`).
pub fn survey() {
    const ROWS: i32 = 33;
    println!("\nThe island (. sea, ~ sand, \" grass, ^ rock), −256 m to +256 m:");
    for row in 0..ROWS {
        let z = -WORLD_SIZE * 0.5 + WORLD_SIZE * row as f32 / (ROWS - 1) as f32;
        let line: String = (0..ROWS)
            .map(|column| {
                let x = -WORLD_SIZE * 0.5 + WORLD_SIZE * column as f32 / (ROWS - 1) as f32;
                let height = height_at(x, z);
                if height < SEA_LEVEL {
                    return '.';
                }
                let weights = splat(x, z);
                let biggest = (0..LAYER_NAMES.len()).max_by_key(|&i| weights[i]).unwrap();
                [' ', '~', '"', '^'][biggest + 1]
            })
            .collect();
        println!("{line}  z = {z:>6.0}");
    }
    println!(
        "
The ground along the pier's line (x = {}):",
        crate::PIER_X
    );
    for i in 0..16 {
        report(crate::PIER_X, crate::PIER_Z - 12.0 + i as f32 * 2.0);
    }
    println!(
        "
The hut, and the waypoints of the walk in order:"
    );
    report(crate::HUT[0], crate::HUT[1]);
    for [x, z] in crate::WALK {
        report(x, z);
    }
}

/// One line of the survey: where the ground is at a point, and what is painted on it.
fn report(x: f32, z: f32) {
    let weights = splat(x, z);
    let biggest = (0..LAYER_NAMES.len()).max_by_key(|&i| weights[i]).unwrap();
    println!(
        "  ({x:>6.1}, {z:>6.1})  height {:>6.2} m  slope {:>5.1}°  {}",
        height_at(x, z),
        slope_at(x, z),
        LAYER_NAMES[biggest]
    );
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in 0..1, smoothly interpolated between integer lattice points.
fn noise(x: f32, z: f32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let corner = |dx: f32, dz: f32| lattice(x0 + dx, z0 + dz);
    let top = corner(0.0, 0.0) + (corner(1.0, 0.0) - corner(0.0, 0.0)) * sx;
    let bottom = corner(0.0, 1.0) + (corner(1.0, 1.0) - corner(0.0, 1.0)) * sx;
    top + (bottom - top) * sz
}

/// Octaves at most, each half the size and half the weight, normalized to 0..1.
fn fbm(x: f32, z: f32, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut total = 0.0;
    let mut amplitude = 1.0;
    let mut frequency = 1.0;
    for _ in 0..octaves {
        sum += amplitude * noise(x * frequency, z * frequency);
        total += amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    sum / total
}

fn lattice(x: f32, z: f32) -> f32 {
    let key = (x as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    unit(mix(key))
}

/// SplitMix64's finalizer: the hash the engine's own scatter uses.
fn mix(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// A hash as a number in 0..1.
fn unit(value: u64) -> f32 {
    (value >> 40) as f32 / 16_777_216.0
}
