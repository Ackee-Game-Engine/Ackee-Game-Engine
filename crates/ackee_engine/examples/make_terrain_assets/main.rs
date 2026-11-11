//! Generates the island's terrain and sounds in `samples/terrain_assets`: the island itself
//! (8 × 8 tiles with its splat layers, grass density and painted palms), the foliage layers that
//! name its plants, and the footstep sounds.
//!
//! cargo run --release -p ackee_engine --example make_terrain_assets
//!
//! The output is deterministic: running it again writes the same bytes, so the terrain keeps
//! its content hash (which the network handshake compares) and the parity run keeps its
//! screenshots.
//!
//! Since Phase 71 the island's art is not made here: the ground layers' textures, the plants
//! the foliage layers draw and the rocks, jetty, lighthouse and driftwood that dress the scene
//! come from the Blender and Python scripts in `tools/blender_art/island` (its README says how
//! to make them again), and the layers below only name them.

mod island;

use std::path::{Path, PathBuf};

const RATE: u32 = 44_100;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/terrain_assets");
    foliage(&root);
    sounds(&root);
    terrain(&root);
}

/// The foliage layers: grass and bushes follow the density map, palms are painted in the
/// tiles.
fn foliage(root: &Path) {
    let grass = r#"// Grass on the island's meadows: scattered from the density map, never stored. The tufts
// are made in Blender (tools/blender_art/island/plants.py).
(
    version: 1,
    lods: [
        (mesh: "models/grass_tuft.glb", distance: 30.0),
        (mesh: "models/grass_tuft_far.glb", distance: 60.0),
    ],
    density: 3.0,
    scale: (0.7, 1.35),
    random_yaw: true,
    max_tilt: 14.0,
    align_to_ground: 0.6,
    slope: (0.0, 34.0),
    height: Some((14.0, 92.0)),
    cull_distance: 75.0,
    wind: (strength: 0.18, frequency: 0.9),
)
"#;
    let bush = r#"// Sea-grape bushes among the grass: scattered from the same density map, far more thinly, and
// drawn further out. Made in Blender (tools/blender_art/island/plants.py) with a coarser level of
// its own.
(
    version: 1,
    lods: [
        (mesh: "models/bush.glb", distance: 35.0),
        (mesh: "models/bush_far.glb", distance: 90.0),
    ],
    density: 0.035,
    scale: (0.7, 1.4),
    random_yaw: true,
    max_tilt: 6.0,
    align_to_ground: 0.4,
    slope: (0.0, 30.0),
    height: Some((14.0, 80.0)),
    cull_distance: 140.0,
    wind: (strength: 0.05, frequency: 0.7),
    shadows: true,
)
"#;
    let palm = r#"// Palms painted on the island's tiles, each with a capsule collider to walk into. Made in
// Blender (tools/blender_art/island/plants.py) with two coarser levels of its own; past the last
// the layer is drawn as an octahedral impostor baked from it (Phase 51g).
(
    version: 1,
    lods: [
        (mesh: "models/palm.glb", distance: 40.0),
        (mesh: "models/palm_mid.glb", distance: 110.0),
        (mesh: "models/palm_far.glb", distance: 200.0),
    ],
    scale: (0.9, 1.25),
    random_yaw: true,
    max_tilt: 7.0,
    align_to_ground: 0.25,
    slope: (0.0, 26.0),
    cull_distance: 450.0,
    wind: (strength: 0.06, frequency: 0.5),
    shadows: true,
    collider: Some((radius: 0.35, height: 5.4)),
    impostor: Some((distance: 160.0, fade: 30.0)),
)
"#;
    for (name, text) in [("grass", grass), ("bush", bush), ("palm", palm)] {
        let path = root.join(format!("foliage/{name}.foliage.ron"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        wrote(&path);
    }
}

/// A footstep per ground the island has: filtered noise, dull on sand, brighter on grass and
/// sharp on rock.
fn sounds(root: &Path) {
    for (name, seconds, brightness, gain) in [
        ("step_sand", 0.11, 0.12, 0.45),
        ("step_grass", 0.13, 0.30, 0.40),
        ("step_rock", 0.09, 0.70, 0.50),
    ] {
        let samples = step(seconds, brightness, gain);
        let path = root.join(format!("sounds/{name}.wav"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        ackee_engine::audio::write_wav(&path, RATE, &samples).unwrap();
        wrote(&path);
    }
}

/// A burst of noise through a one-pole low-pass filter, with a quick attack and decay.
/// `brightness` is how much of the raw noise passes: sand keeps the thud, rock the click.
fn step(seconds: f32, brightness: f32, gain: f32) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut state = 0.0f32;
    let mut noise = 0x2545_F491_4F6C_DD1Du64;
    (0..count)
        .map(|i| {
            noise = noise
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let raw = ((noise >> 40) as f32 / 8_388_608.0) - 1.0;
            state += (raw - state) * brightness;
            let t = i as f32 / count as f32;
            let envelope = (t * 90.0).min(1.0) * (-9.0 * t).exp();
            state * envelope * gain
        })
        .collect()
}

/// The island itself: the manifest and its 64 tiles.
fn terrain(root: &Path) {
    let mut island = island::island();
    island.check_seams().expect("the island's seams line up");
    let manifest = root.join("terrain/island.terrain.ron");
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    let report = island.save(&manifest).unwrap();
    wrote(&manifest);
    let trees: usize = island
        .manifest
        .tile_coords()
        .map(|(x, z)| island.tile(x, z).trees().len())
        .sum();
    let bytes: u64 = island
        .manifest
        .tile_coords()
        .filter_map(|(x, z)| {
            std::fs::metadata(ackee_terrain::tile_path(&manifest, x, z))
                .ok()
                .map(|m| m.len())
        })
        .sum();
    println!(
        "wrote {} tiles ({:.1} MB) with {trees} palms; the terrain hashes to {:016x}",
        report.written.len(),
        bytes as f64 / 1_048_576.0,
        island.manifest.content_hash()
    );
    if std::env::args().any(|arg| arg == "--survey") {
        island::survey();
    }
}

fn wrote(path: &Path) {
    println!("wrote {}", path.display());
}
