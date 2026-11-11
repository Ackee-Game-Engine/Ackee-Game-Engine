//! The island: an 8 × 8-tile heightfield two kilometers across, its splat layers, the grass
//! density map and the palms painted on it.
//!
//! Everything is a function of the vertex's place in the whole grid, so tiles that share an
//! edge get the same heights and weights and the seams check passes. The noise is an
//! integer-hashed value noise (SplitMix64), so the island is the same on every machine — which
//! matters twice over: the parity run compares C++ and Rust frame by frame, and the terrain's
//! content hash is part of the network handshake.

use ackee_terrain::foliage::GrassLayer;
use ackee_terrain::tile::{CELL_RESOLUTION, MAX_LAYERS, TreeInstance, VERTEX_RESOLUTION};
use ackee_terrain::{TerrainAsset, TerrainLayer};

/// Tiles across and deep: 8 × 8 tiles of 250 m.
pub const TILES: (u32, u32) = (8, 8);
/// Meters along X, and so along Z: the island is 2 × 2 km.
pub const WORLD_SIZE: f32 = 2000.0;
/// Meters between the terrain's base (height 0) and its highest sample.
pub const HEIGHT_SCALE: f32 = 140.0;
/// The water surface, in meters above the terrain's base. The level puts the sea plane here.
pub const SEA_LEVEL: f32 = 12.0;
/// How far the shore is from the middle, before the shoreline noise moves it.
const SHORE: f32 = 760.0;

/// Vertices along one side of the whole grid.
const VERTICES: u32 = TILES.0 * CELL_RESOLUTION + 1;
/// Meters between neighbouring vertices.
const STEP: f32 = WORLD_SIZE / (VERTICES - 1) as f32;

/// The splat layers, in weight order. Gameplay code tells surfaces apart by these names, so
/// the footstep sounds follow them.
pub const LAYER_NAMES: [&str; 4] = ["sand", "grass", "dirt", "rock"];

/// The island's terrain, ready to save.
pub fn island() -> TerrainAsset {
    let layers = vec![
        layer("sand", [1.0, 0.98, 0.92], 6.0),
        layer("grass", [0.92, 1.0, 0.9], 5.0),
        layer("dirt", [1.0, 0.95, 0.88], 4.0),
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
        tile.set_trees(palms(tx, tz));
    }

    terrain.manifest.grass = vec![
        GrassLayer {
            foliage: "foliage/grass.foliage.ron".into(),
            layer: Some("grass".into()),
        },
        GrassLayer {
            foliage: "foliage/bush.foliage.ron".into(),
            layer: Some("grass".into()),
        },
    ];
    terrain.manifest.trees = vec!["foliage/palm.foliage.ron".into()];
    terrain.update_hashes();
    terrain
}

/// A splat layer wearing the procedural maps `tools/blender_art/island/textures.py` paints for
/// it: an albedo with the blend height in its alpha, a normal map and an
/// occlusion-roughness-metallic map.
fn layer(name: &str, albedo: [f32; 3], size: f32) -> TerrainLayer {
    let mut layer = TerrainLayer::new(name).with_albedo(albedo);
    layer.albedo_texture = Some(format!("textures/ground_{name}.png"));
    layer.normal_texture = Some(format!("textures/ground_{name}_normal.png"));
    layer.orm_texture = Some(format!("textures/ground_{name}_orm.png"));
    layer.size = size;
    layer
}

/// The world position of one vertex of one tile, in the terrain's own space (the middle of
/// the grid is the origin).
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

/// Meters above the terrain's base at a point in the terrain's space.
///
/// A sea bed a few meters under the water rises through a beach into hills, with the
/// shoreline pushed in and out by its own noise so the island isn't a circle.
pub fn height_at(x: f32, z: f32) -> f32 {
    let radius = (x * x + z * z).sqrt();
    let wobble = 150.0 * (fbm(x * 0.0015, z * 0.0015, 3) - 0.5);
    // −1 out at sea, 0 about where the beach is, 1 in the middle of the island.
    let inland = ((SHORE + wobble - radius) / SHORE).clamp(-1.0, 1.0);
    let hills = fbm(x * 0.0045, z * 0.0045, 5);
    let detail = fbm(x * 0.02, z * 0.02, 3) - 0.5;
    let land = smoothstep(0.0, 0.8, inland);
    (SEA_LEVEL - 8.0)
        + 26.0 * smoothstep(-0.28, 0.1, inland)
        + 94.0 * land.powf(1.6) * (0.45 + 0.55 * hills)
        + 5.0 * land * detail
}

/// The ground's slope in degrees, from the heights a vertex apart.
fn slope_at(x: f32, z: f32) -> f32 {
    let dx = (height_at(x + STEP, z) - height_at(x - STEP, z)) / (2.0 * STEP);
    let dz = (height_at(x, z + STEP) - height_at(x, z - STEP)) / (2.0 * STEP);
    (dx * dx + dz * dz).sqrt().atan().to_degrees()
}

/// The splat weights at a point: sand along the water, grass on the gentle ground above it,
/// dirt where it steepens and rock on cliffs and the peaks.
fn splat(x: f32, z: f32) -> [u8; MAX_LAYERS] {
    let height = height_at(x, z);
    let slope = slope_at(x, z);
    let patch = fbm(x * 0.03, z * 0.03, 2);

    let sand = smoothstep(SEA_LEVEL + 6.0, SEA_LEVEL - 2.0, height);
    let rock = smoothstep(30.0, 42.0, slope).max(smoothstep(86.0, 108.0, height));
    let dirt = smoothstep(19.0, 30.0, slope) * (1.0 - rock) + 0.25 * patch * (1.0 - sand);
    let grass = (1.0 - sand.max(rock)).max(0.0) * (0.75 + 0.5 * patch);

    let weights = [sand, grass, dirt, rock];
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

/// How much grass grows in a cell: full where grass is painted on gentle ground, none on the
/// beach, the cliffs and under water.
fn density(x: f32, z: f32) -> u8 {
    let weights = splat(x, z);
    let grass = f32::from(weights[1]) / 255.0;
    let height = height_at(x, z);
    if height < SEA_LEVEL + 2.0 || slope_at(x, z) > 34.0 {
        return 0;
    }
    let thinning = 0.55 + 0.45 * fbm(x * 0.012, z * 0.012, 3);
    (grass * thinning * 255.0).clamp(0.0, 255.0) as u8
}

/// The palms of one tile: a jittered lattice about 18 m apart, kept where the ground is
/// grassy or sandy enough, gentle and above the water.
fn palms(tx: u32, tz: u32) -> Vec<TreeInstance> {
    /// Cells between lattice points: 18 m at this tile size.
    const SPACING: u32 = 18;
    let mut trees = Vec::new();
    for row in (0..CELL_RESOLUTION).step_by(SPACING as usize) {
        for column in (0..CELL_RESOLUTION).step_by(SPACING as usize) {
            let seed = mix(u64::from(tx) << 40
                | u64::from(tz) << 24
                | u64::from(column) << 12
                | u64::from(row));
            let jitter_x = unit(seed) * SPACING as f32 * 0.8;
            let jitter_z = unit(mix(seed ^ 0x9E37_79B9)) * SPACING as f32 * 0.8;
            let (cell_x, cell_z) = (column as f32 + jitter_x, row as f32 + jitter_z);
            if cell_x >= CELL_RESOLUTION as f32 || cell_z >= CELL_RESOLUTION as f32 {
                continue;
            }
            let (x, z) = vertex(tx, tz, 0, 0);
            let (x, z) = (x + cell_x * STEP, z + cell_z * STEP);
            let height = height_at(x, z);
            let weights = splat(x, z);
            let grassy = f32::from(weights[1]) + 0.6 * f32::from(weights[0]);
            if !(SEA_LEVEL + 3.0..=84.0).contains(&height)
                || slope_at(x, z) > 24.0
                || grassy < 150.0
                || unit(mix(seed ^ 0x5DEE_CE66)) > 0.7
            {
                continue;
            }
            trees.push(TreeInstance {
                column: cell_x,
                row: cell_z,
                yaw: unit(mix(seed ^ 0x1234_5678)) * std::f32::consts::TAU,
                scale: 0.8 + 0.5 * unit(mix(seed ^ 0xABCD_EF01)),
                layer: 0,
            });
        }
    }
    trees
}

/// Prints a map of the island and a few points' ground, for placing the level's entities by
/// hand (`--survey`).
pub fn survey() {
    const ROWS: i32 = 33;
    println!("\nThe island (. sea, ~ sand, \" grass, : dirt, ^ rock), −1000 m to +1000 m:");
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
                [' ', '~', '"', ':', '^'][biggest + 1]
            })
            .collect();
        println!("{line}  z = {z:>7.0}");
    }
    println!("\nGround at a few points:");
    let mut points: Vec<(f32, f32)> = (0..10).map(|i| (0.0, 800.0 + i as f32 * 10.0)).collect();
    points.extend([
        (-15.0, 780.0),
        (-9.0, 786.0),
        (-3.0, 780.0),
        (3.0, 786.0),
        (9.0, 780.0),
        (15.0, 786.0),
        (0.0, 760.0),
        (0.0, 700.0),
        (0.0, 200.0),
    ]);
    for (x, z) in points {
        let weights = splat(x, z);
        let biggest = (0..LAYER_NAMES.len()).max_by_key(|&i| weights[i]).unwrap();
        println!(
            "  ({x:>7.1}, {z:>7.1})  height {:>6.2} m  slope {:>5.1}°  {}",
            height_at(x, z),
            slope_at(x, z),
            LAYER_NAMES[biggest]
        );
    }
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

/// Five octaves at most, each half the size and half the weight, normalized to 0..1.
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
