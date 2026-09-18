//! Generates the binary assets of `samples/gallery_assets`: the statues virtual geometry is
//! asked to stream, the pedestals they stand on, and a prefab per statue.
//!
//! cargo run --release -p ackee_engine --example make_gallery_assets -- [rings]
//!
//! The output is deterministic — the same bytes every run, on any thread count — so the parity
//! screenshots keep matching and a pack keeps its content hash.
//!
//! # Why statues
//!
//! The warehouse is the scene where *culling* has something to do. The gallery is the scene
//! where **detail** has: one surface of hundreds of thousands of triangles, seen from a metre
//! away and from thirty, with nothing in front of it. A crate has forty triangles and is either
//! drawn or not; a statue has a quarter of a million and the only question worth asking is how
//! many of them this frame needs. That is what a cluster DAG answers, and there is no way to
//! ask it of a warehouse.
//!
//! Each statue is a sphere displaced by layered value noise — a lumpy, folded shape with
//! detail at several scales, which is what makes a coarse level of it visibly coarse. The
//! pedestals are boxes stacked by a rule that subdivides, so they are angular where the statues
//! are smooth and the two tell apart at a glance.
//!
//! # Size
//!
//! `rings` sets how finely a statue is tessellated; the default is what the repository carries.
//! The builder is linear in triangles (`cargo run -p ackee_geometry --example time_build`
//! measures it), so a statue of two million takes about sixteen seconds and a hundred of them
//! would be a gallery of two hundred million triangles — which is what the pipeline is for and
//! what `docs/perf.md` reports, rather than what is committed here.

mod mesh;

use std::path::{Path, PathBuf};

use mesh::Mesh;

/// Statue models. Each is placed several times, so the scene has more statues than models and
/// the streamer has two instances of one asset at different distances to tell apart.
const STATUES: usize = 5;
/// Pedestal models, one per statue family.
const PEDESTALS: usize = 3;

/// Rings around a statue by default. The segments follow at twice this, so a statue is about
/// `rings * rings * 4` triangles: 61 000 at the default, which is a DAG eleven levels deep and
/// a hundred and thirty pages to stream.
const DEFAULT_RINGS: usize = 124;

/// Palette columns shared by every model, so one texture serves them all.
const MARBLE: usize = 0;
const MARBLE_VEIN: usize = 1;
const BRONZE: usize = 2;
const BRONZE_DARK: usize = 3;
const STONE: usize = 4;
const STONE_DARK: usize = 5;
const PALETTE: [[u8; 3]; 6] = [
    [226, 222, 214], // marble
    [196, 190, 178], // marble, veined
    [176, 124, 66],  // bronze
    [126, 84, 42],   // bronze, in shadow
    [148, 144, 136], // pedestal stone
    [112, 108, 102], // pedestal stone, in shadow
];

fn main() {
    let rings = std::env::args()
        .nth(1)
        .and_then(|a| a.parse::<usize>().ok())
        .unwrap_or(DEFAULT_RINGS)
        .clamp(8, 4096);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/gallery_assets");
    let mut triangles = 0;
    for index in 0..STATUES {
        triangles += statue(&root, index, rings);
    }
    for index in 0..PEDESTALS {
        triangles += pedestal(&root, index);
    }
    prefabs(&root);
    println!(
        "{STATUES} statues at {rings} rings and {PEDESTALS} pedestals: {triangles} triangles of \
         source geometry"
    );
}

/// One statue: a sphere whose radius is displaced by layered value noise, then smoothed.
///
/// The noise is hashed from the integer ring and segment rather than sampled from a table, so
/// the same statue comes out of every run on every machine. Layered, because one scale of
/// wobble is a blob: four octaves give the folds that a coarse cluster cannot keep and a fine
/// one can, which is the whole thing the sample is about.
fn statue(root: &Path, index: usize, rings: usize) -> usize {
    let segments = rings * 2;
    let mut mesh = Mesh::new(&PALETTE);
    let seed = 0x9e37_79b9u32.wrapping_mul(index as u32 + 1);
    let colour = match index % 2 {
        0 => mesh.uv(MARBLE),
        _ => mesh.uv(BRONZE),
    };
    let vein = match index % 2 {
        0 => mesh.uv(MARBLE_VEIN),
        _ => mesh.uv(BRONZE_DARK),
    };

    // A ring of vertices per latitude, the seam shared around, and the poles a single vertex
    // each — so the surface is closed and the simplifier has no border to lock.
    let mut ring_bases = Vec::with_capacity(rings + 1);
    for ring in 0..=rings {
        let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
        let base = mesh.vertex_count() as u32;
        let count = if ring == 0 || ring == rings {
            1
        } else {
            segments
        };
        for segment in 0..count {
            let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let direction = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
            let radius = 1.0 + displacement(seed, direction) * 0.28;
            // The veining follows the displacement, so the darker colour lands in the folds.
            let uv = if displacement(seed ^ 0x5bf0_3635, direction) > 0.15 {
                vein
            } else {
                colour
            };
            mesh.vertex(
                [
                    direction[0] * radius,
                    direction[1] * radius + 1.0,
                    direction[2] * radius,
                ],
                uv,
            );
        }
        ring_bases.push((base, count));
    }
    for ring in 0..rings {
        let (low, low_count) = ring_bases[ring];
        let (high, high_count) = ring_bases[ring + 1];
        for segment in 0..segments {
            let next = (segment + 1) % segments;
            let a = low + (segment % low_count.max(1)) as u32;
            let b = low + (next % low_count.max(1)) as u32;
            let c = high + (segment % high_count.max(1)) as u32;
            let d = high + (next % high_count.max(1)) as u32;
            mesh.face(a, c, d);
            mesh.face(a, d, b);
        }
    }
    mesh.smooth();

    write(
        &root.join(format!("models/statue{index}.gltf")),
        &mesh.gltf(&format!("Statue {index}")),
    );
    // The settings file is what makes it virtual geometry, wherever it is named. Without it a
    // scene naming `Gltf` would put a quarter of a million triangles on the vertex path.
    write(
        &root.join(format!("models/statue{index}.gltf.model.ron")),
        &format!(
            "// Statue {index} is virtual geometry: cooked into a cluster DAG and streamed a page\n\
             // at a time. Generated by make_gallery_assets.\n(\n    virtual: true,\n)\n"
        ),
    );
    mesh.triangle_count()
}

/// Layered value noise on a direction, hashed from the integers a direction quantizes to.
///
/// Four octaves, each twice the frequency and half the amplitude of the one before. Hashed
/// rather than interpolated from a table so it needs no state, and quantized to integers so it
/// gives the same answer bit for bit however it was reached.
fn displacement(seed: u32, direction: [f32; 3]) -> f32 {
    let mut value = 0.0;
    let mut amplitude = 1.0;
    let mut frequency = 2.0;
    for octave in 0..4u32 {
        value += amplitude
            * smooth_noise(
                seed.wrapping_add(octave.wrapping_mul(0x85eb_ca6b)),
                [
                    direction[0] * frequency,
                    direction[1] * frequency,
                    direction[2] * frequency,
                ],
            );
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    value
}

/// Value noise: the eight lattice corners around a point, blended by a smoothstep.
fn smooth_noise(seed: u32, at: [f32; 3]) -> f32 {
    let floor = at.map(f32::floor);
    let fraction = [at[0] - floor[0], at[1] - floor[1], at[2] - floor[2]];
    let weight = fraction.map(|f| f * f * (3.0 - 2.0 * f));
    let cell = floor.map(|f| f as i32);
    let mut value = 0.0;
    for corner in 0..8u32 {
        let offset = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
        let mut w = 1.0;
        for axis in 0..3 {
            w *= if offset[axis] == 0 {
                1.0 - weight[axis]
            } else {
                weight[axis]
            };
        }
        let corner_cell = [
            cell[0] + offset[0] as i32,
            cell[1] + offset[1] as i32,
            cell[2] + offset[2] as i32,
        ];
        value += w * lattice(seed, corner_cell);
    }
    value
}

/// A number in `-1..1` for a lattice point, from an integer hash.
fn lattice(seed: u32, cell: [i32; 3]) -> f32 {
    let mut hash = seed;
    for axis in cell {
        hash ^= axis as u32;
        hash = hash.wrapping_mul(0x27d4_eb2d);
        hash ^= hash >> 15;
    }
    (hash >> 8) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0
}

/// One pedestal: a stack of boxes, each a little smaller and turned a quarter from the one
/// below, subdivided by a rule so the silhouette is angular where the statues are smooth.
fn pedestal(root: &Path, index: usize) -> usize {
    let mut mesh = Mesh::new(&PALETTE);
    let steps = 3 + index;
    let mut half = 0.9;
    let mut height = 0.0;
    for step in 0..steps {
        let thickness = 0.22 - step as f32 * 0.03;
        let colour = if step % 2 == 0 { STONE } else { STONE_DARK };
        mesh.box_between(
            [-half, height, -half],
            [half, height + thickness, half],
            colour,
        );
        height += thickness;
        half *= 0.86;
        // A smaller block at each corner of the step, which is the fractal part: the outline
        // gains a notch at every level rather than simply tapering.
        if step + 1 < steps {
            let notch = half * 0.28;
            for corner in 0..4u32 {
                let x = if corner & 1 == 0 { -half } else { half - notch };
                let z = if corner & 2 == 0 { -half } else { half - notch };
                mesh.box_between(
                    [x, height, z],
                    [x + notch, height + thickness * 0.5, z + notch],
                    STONE_DARK,
                );
            }
        }
    }
    // Every face has four vertices of its own, so averaging the faces into them is still one
    // normal a face — flat shading, which is what a stack of blocks wants. Without it a
    // pedestal's normals are the zeroes `Mesh::vertex` left, and a zero normal shades black.
    mesh.smooth();
    write(
        &root.join(format!("models/pedestal{index}.gltf")),
        &mesh.gltf(&format!("Pedestal {index}")),
    );
    mesh.triangle_count()
}

/// A prefab per statue and pedestal, so the scene can place them without naming a mesh and a
/// material at every one.
fn prefabs(root: &Path) {
    for index in 0..STATUES {
        write(
            &root.join(format!("prefabs/statue{index}.ron")),
            &format!(
                "// Gallery statue {index}, generated by make_gallery_assets. `Virtual` is what\n\
                 // puts it on the cluster path; the settings file beside the model says the same\n\
                 // thing for every other reference to it.\n(\n    \
                 name: Some(\"Statue\"),\n    \
                 mesh: Some(Virtual(\"models/statue{index}.gltf\")),\n    \
                 material: Some((roughness: 0.55, metallic: {})),\n    \
                 components: [(type: \"Turntable\", properties: {{ \"speed\": {} }})],
)
",
                if index % 2 == 0 { "0.0" } else { "0.8" },
                0.12 + index as f32 * 0.035,
            ),
        );
    }
    for index in 0..PEDESTALS {
        write(
            &root.join(format!("prefabs/pedestal{index}.ron")),
            &format!(
                "// Gallery pedestal {index}, generated by make_gallery_assets. An ordinary mesh:\n\
                 // a few hundred triangles has nothing to stream.\n(\n    \
                 name: Some(\"Pedestal\"),\n    \
                 mesh: Some(Gltf(\"models/pedestal{index}.gltf\")),\n    \
                 material: Some((roughness: 0.9, metallic: 0.0)),\n)\n"
            ),
        );
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("make the asset directory");
    }
    std::fs::write(path, text).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}
