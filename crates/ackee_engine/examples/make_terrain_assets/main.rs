//! Generates the binary assets of `samples/terrain_assets`: the island terrain (8 × 8 tiles
//! with its splat layers, grass density and painted palms), the four ground textures, the
//! grass and palm meshes, their foliage layers and the footstep sounds.
//!
//! cargo run --release -p ackee_engine --example make_terrain_assets
//!
//! The output is deterministic: running it again writes the same bytes, so the terrain keeps
//! its content hash (which the network handshake compares) and the parity run keeps its
//! screenshots.

mod island;
mod mesh;

use std::path::{Path, PathBuf};

use mesh::Mesh;

const RATE: u32 = 44_100;

/// Palette columns shared by the foliage meshes.
const TRUNK: usize = 0;
const FROND: usize = 1;
const BLADE: usize = 2;
const DRY: usize = 3;
const PALETTE: [[u8; 3]; 4] = [
    [122, 92, 62],  // palm trunk
    [64, 128, 58],  // palm fronds
    [104, 156, 72], // grass blade
    [146, 158, 84], // dry grass blade
];

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/terrain_assets");
    textures(&root);
    meshes(&root);
    foliage(&root);
    sounds(&root);
    terrain(&root);
}

/// The four ground textures. Each is a patch of its own colour noise; the alpha channel is
/// the height layers blend by, so gravel and rock poke through grass rather than fading into
/// it in a straight line.
fn textures(root: &Path) {
    const SIZE: u32 = 128;
    let grounds: [(&str, [u8; 3], [u8; 3], f32); 4] = [
        ("sand", [214, 198, 160], [186, 168, 132], 0.35),
        ("grass", [96, 132, 66], [70, 104, 48], 0.5),
        ("dirt", [134, 110, 82], [104, 84, 62], 0.6),
        ("rock", [136, 134, 130], [92, 92, 94], 0.8),
    ];
    for (name, light, dark, contrast) in grounds {
        let image = image::RgbaImage::from_fn(SIZE, SIZE, |x, y| {
            // Two octaves of hashed noise, tiling so repeats don't show a seam.
            let coarse = tiling_noise(x, y, SIZE, 8);
            let fine = tiling_noise(x, y, SIZE, 32);
            let t = (0.5 + contrast * (0.65 * coarse + 0.35 * fine - 0.5)).clamp(0.0, 1.0);
            let channel = |i: usize| {
                (f32::from(dark[i]) + (f32::from(light[i]) - f32::from(dark[i])) * t) as u8
            };
            // Blend height: the brighter, coarser bumps sit on top.
            let height = (60.0 + 195.0 * coarse) as u8;
            image::Rgba([channel(0), channel(1), channel(2), height])
        });
        let path = root.join(format!("textures/{name}.png"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image.save(&path).unwrap();
        wrote(&path);
    }
}

/// Noise that repeats every `SIZE` texels, so a tiled ground texture has no seams.
fn tiling_noise(x: u32, y: u32, size: u32, cells: u32) -> f32 {
    let scale = cells as f32 / size as f32;
    let (fx, fy) = (x as f32 * scale, y as f32 * scale);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
    let corner = |dx: u32, dy: u32| {
        let (cx, cy) = ((x0 as u32 + dx) % cells, (y0 as u32 + dy) % cells);
        let key = u64::from(cx) << 32 | u64::from(cy) << 8 | u64::from(cells);
        let mut value = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((value ^ (value >> 31)) >> 40) as f32 / 16_777_216.0
    };
    let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * sx;
    let bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * sx;
    top + (bottom - top) * sy
}

/// The foliage meshes: a grass tuft and a palm, each with a cheaper version for the distance.
fn meshes(root: &Path) {
    let mut tuft = Mesh::new(&PALETTE);
    for (i, (angle, height)) in [(0.0, 0.42), (2.1, 0.34), (4.3, 0.38), (5.6, 0.28)]
        .into_iter()
        .enumerate()
    {
        let direction = [f32::cos(angle), f32::sin(angle)];
        let color = if i % 3 == 2 { DRY } else { BLADE };
        tuft.blade(direction, 0.055, height, 0.12, color);
    }
    let mut tuft_far = Mesh::new(&PALETTE);
    tuft_far.blade([1.0, 0.0], 0.075, 0.36, 0.1, BLADE);
    tuft_far.blade([0.0, 1.0], 0.075, 0.3, 0.1, DRY);

    // A palm: a slightly tapered trunk with fronds hanging from the top.
    let mut palm = Mesh::new(&PALETTE);
    palm.taper(0.0, 5.4, 0.22, 0.14, 6, TRUNK);
    for i in 0..7 {
        let angle = std::f32::consts::TAU * i as f32 / 7.0;
        let direction = [angle.cos(), angle.sin()];
        frond(&mut palm, direction, 5.4, 2.6, 0.55);
    }
    let mut palm_far = Mesh::new(&PALETTE);
    palm_far.taper(0.0, 5.4, 0.2, 0.14, 4, TRUNK);
    for i in 0..3 {
        let angle = std::f32::consts::TAU * i as f32 / 3.0;
        frond(&mut palm_far, [angle.cos(), angle.sin()], 5.4, 2.6, 0.75);
    }

    for (name, mesh) in [
        ("grass_tuft", &tuft),
        ("grass_tuft_far", &tuft_far),
        ("palm", &palm),
        ("palm_far", &palm_far),
    ] {
        let path = root.join(format!("models/{name}.gltf"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, mesh.gltf(name, true)).unwrap();
        wrote(&path);
    }
}

/// One frond: a quad from the trunk's top out and down, tapering to a point.
fn frond(mesh: &mut Mesh, direction: [f32; 2], top: f32, length: f32, width: f32) {
    let across = [-direction[1] * width * 0.5, direction[0] * width * 0.5];
    let base = [0.0, top, 0.0];
    let tip = [
        direction[0] * length,
        top - length * 0.45,
        direction[1] * length,
    ];
    let middle = [
        direction[0] * length * 0.5,
        top + 0.25,
        direction[1] * length * 0.5,
    ];
    mesh.quad(
        [
            [base[0] - across[0], base[1], base[2] - across[1]],
            [base[0] + across[0], base[1], base[2] + across[1]],
            [middle[0] + across[0], middle[1], middle[2] + across[1]],
            [middle[0] - across[0], middle[1], middle[2] - across[1]],
        ],
        FROND,
    );
    mesh.triangle(
        [
            [middle[0] - across[0], middle[1], middle[2] - across[1]],
            [middle[0] + across[0], middle[1], middle[2] + across[1]],
            tip,
        ],
        FROND,
    );
}

/// The foliage layers: grass follows the density map, palms are painted in the tiles.
fn foliage(root: &Path) {
    let grass = r#"// Grass on the island's meadows: scattered from the density map, never stored.
(
    version: 1,
    lods: [
        (mesh: "models/grass_tuft.gltf", distance: 30.0),
        (mesh: "models/grass_tuft_far.gltf", distance: 60.0),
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
    let palm = r#"// Palms painted on the island's tiles, each with a capsule collider to walk into.
(
    version: 1,
    lods: [
        (mesh: "models/palm.gltf", distance: 90.0),
        (mesh: "models/palm_far.gltf", distance: 240.0),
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
)
"#;
    for (name, text) in [("grass", grass), ("palm", palm)] {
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
