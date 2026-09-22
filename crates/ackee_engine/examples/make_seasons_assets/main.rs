//! Generates the seasons sample's assets in `samples/seasons_assets`: the island, the ground
//! textures, the hut, the pier, the banner, the grass and the reeds, the islander Isla with her
//! animation graph, and every sound the day makes.
//!
//! Everything here is built by this repository's own code out of arithmetic — the heightfield,
//! the splat and density maps, the meshes, the character, the clips, the footsteps, the thunder
//! and the three ambience beds — so nothing in `samples/seasons_assets` was downloaded, recorded
//! or bought, and running this again on any machine writes the same bytes.
//! `samples/seasons_assets/LICENSES.md` says so file by file.
//!
//! The scene itself (`level.ron`), the input map and the replay are written by hand and
//! committed beside what this writes, the way every other sample's are.
//!
//! cargo run --release -p ackee_engine --example make_seasons_assets
//!
//! With `--survey` it also prints a map of the island and the ground along the pier's line and
//! at the corners of the walk, which is how the level's entities were placed.

mod character;
mod graph;
mod island;
mod mesh;
mod props;
mod sounds;

// The portrait's clips, written by humanoid role in the model's own space. They are a function
// of the skeleton and this is the same base's skeleton, so the sample reaches across for them
// rather than keeping a second copy that would drift.
#[path = "../make_portrait_assets/clips.rs"]
mod clips;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Where the hut stands, in metres along X and Z of the terrain's own space. The level repeats
/// it; `--survey` prints the ground there.
pub const HUT: [f32; 2] = [0.0, 158.0];
/// Where the pier runs out from, along X.
pub const PIER_X: f32 = 5.2;
/// Where the pier's landward end sits, along Z. It runs out from there along +Z.
pub const PIER_Z: f32 = 166.0;

/// The waypoints of the walk, in the order `Walker` takes them and then round again: along the
/// front of the hut, down to the beach, out to the end of the pier, back along it and home past
/// the lee behind the hut. The level repeats them; they are here so `--survey` can print the
/// ground and the painted layer at each one, which is how the loop was laid out over the shore.
pub const WALK: [[f32; 2]; 7] = [
    [0.5, 161.0],
    [2.8, 167.0],
    [5.2, 167.8],
    [5.2, 182.0],
    [5.2, 166.6],
    [-4.5, 160.0],
    [-4.0, 152.5],
];

/// How large `samples/seasons_assets` may be. It is committed, so it has to stay small: Isla's
/// model is most of it, her maps and the four terrain tiles a couple of megabytes each, and the
/// rest is the props, three ground textures and eight wavs. Half of what the portrait's
/// directory weighs, for a character seen from twenty metres instead of from one and a half.
const BUDGET: usize = 15 * 1024 * 1024;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/seasons_assets");
    let started = Instant::now();

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.extend(textures());
    files.extend(models());
    files.extend(foliage());
    files.insert(graph::FILE.to_owned(), graph::build().into_bytes());
    files.extend(character::build(&started));

    let mut total = 0;
    for (name, bytes) in &files {
        let path = root.join(name);
        write(&path, bytes);
        total += bytes.len();
    }
    total += sounds(&root);
    total += terrain(&root);
    println!(
        "samples/seasons_assets is {:.2} MiB of generated files, of a {} MiB budget ({:.1?})",
        total as f32 / (1024.0 * 1024.0),
        BUDGET / (1024 * 1024),
        started.elapsed()
    );
    assert!(
        total <= BUDGET,
        "the generated assets are {total} bytes and the budget is {BUDGET}"
    );

    if std::env::args().any(|arg| arg == "--survey") {
        island::survey();
    }
}

/// The three ground textures. Each is a patch of its own colour noise; the alpha channel is the
/// height layers blend by, so rock pokes through grass rather than fading into it in a straight
/// line.
fn textures() -> BTreeMap<String, Vec<u8>> {
    const SIZE: u32 = 128;
    let grounds: [(&str, [u8; 3], [u8; 3], f32); 3] = [
        ("sand", [212, 196, 158], [182, 164, 128], 0.35),
        ("grass", [98, 132, 68], [70, 102, 48], 0.5),
        ("rock", [134, 132, 128], [90, 90, 92], 0.8),
    ];
    let mut out = BTreeMap::new();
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
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode a ground texture");
        out.insert(format!("textures/{name}.png"), png);
    }
    out
}

/// Noise that repeats every `size` texels, so a tiled ground texture has no seams.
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

/// The hut, the pier, the banner and the two scattered plants, each with its own glTF.
fn models() -> BTreeMap<String, Vec<u8>> {
    let (grass, grass_far) = props::grass();
    let (reed, reed_far) = props::reeds();
    // Solids are drawn from one side; blades, fronds and a banner are single surfaces and are
    // drawn from both.
    [
        ("hut", props::hut(), false),
        ("pier", props::pier(), false),
        ("banner", props::banner(), true),
        ("grass_tuft", grass, true),
        ("grass_tuft_far", grass_far, true),
        ("reed", reed, true),
        ("reed_far", reed_far, true),
    ]
    .into_iter()
    .map(|(name, mesh, double_sided)| {
        (
            format!("models/{name}.gltf"),
            mesh.gltf(name, double_sided).into_bytes(),
        )
    })
    .collect()
}

/// The two foliage layers: grass on the meadow above the beach, reeds in the sand below it.
fn foliage() -> BTreeMap<String, Vec<u8>> {
    let grass = r#"// Grass on the island above the beach: scattered from the density map, never stored.
//
// `wind` is a multiplier on whatever the weather is doing, not a wind of its own, so the same
// meadow is still on a clear morning and laid flat in the storm.
(
    version: 1,
    lods: [
        (mesh: "models/grass_tuft.gltf", distance: 26.0),
        (mesh: "models/grass_tuft_far.gltf", distance: 55.0),
    ],
    density: 3.0,
    scale: (0.7, 1.35),
    random_yaw: true,
    max_tilt: 14.0,
    align_to_ground: 0.6,
    slope: (0.0, 30.0),
    cull_distance: 70.0,
    wind: (strength: 0.22, frequency: 0.9),
)
"#;
    let reeds = r#"// Reeds in the sand along the waterline, where the grass stops.
//
// Taller and thinner than the grass and bent further by the same wind, which is what makes the
// gusts readable from the camera: the meadow ripples and the reeds lie over.
(
    version: 1,
    lods: [
        (mesh: "models/reed.gltf", distance: 34.0),
        (mesh: "models/reed_far.gltf", distance: 70.0),
    ],
    density: 1.6,
    scale: (0.8, 1.4),
    random_yaw: true,
    max_tilt: 9.0,
    align_to_ground: 0.3,
    slope: (0.0, 18.0),
    cull_distance: 90.0,
    wind: (strength: 0.34, frequency: 0.7),
)
"#;
    [("grass", grass), ("reeds", reeds)]
        .into_iter()
        .map(|(name, text)| {
            (
                format!("foliage/{name}.foliage.ron"),
                text.as_bytes().to_vec(),
            )
        })
        .collect()
}

/// The island itself: the manifest and its four tiles, which `TerrainAsset::save` writes where
/// the manifest's name puts them. Returns the bytes they came to.
fn terrain(root: &Path) -> usize {
    let mut island = island::island();
    island.check_seams().expect("the island's seams line up");
    let manifest = root.join("terrain/island.terrain.ron");
    std::fs::create_dir_all(manifest.parent().expect("a file has a directory")).expect("create");
    island.save(&manifest).expect("write the island");
    let bytes: u64 = island
        .manifest
        .tile_coords()
        .filter_map(|(x, z)| {
            std::fs::metadata(ackee_terrain::tile_path(&manifest, x, z))
                .ok()
                .map(|m| m.len())
        })
        .sum();
    let manifest_bytes = std::fs::metadata(&manifest).map(|m| m.len()).unwrap_or(0);
    println!(
        "wrote {} tiles ({:.1} MiB) over {} m; the terrain hashes to {:016x}",
        island.manifest.tile_coords().count(),
        bytes as f64 / 1_048_576.0,
        island::WORLD_SIZE,
        island.manifest.content_hash()
    );
    (bytes + manifest_bytes) as usize
}

/// Every wav, written through the engine's own writer (which takes a path rather than handing
/// back bytes, so these are written here instead of going through the map above). Returns the
/// bytes they came to.
fn sounds(root: &Path) -> usize {
    let mut total = 0;
    for (name, samples) in sounds::build() {
        let path = root.join(&name);
        ackee_engine::audio::write_wav(&path, sounds::RATE, &samples).expect("write a wav");
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as usize;
        println!("wrote {} ({} KiB)", path.display(), bytes / 1024);
        total += bytes;
    }
    total
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory")).expect("create");
    std::fs::write(path, bytes).expect("write");
    println!("wrote {} ({} KiB)", path.display(), bytes.len() / 1024);
}
