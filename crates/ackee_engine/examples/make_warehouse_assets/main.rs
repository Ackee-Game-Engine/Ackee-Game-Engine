//! Generates the binary assets of `samples/warehouse_assets`: the props the GPU-driven path is
//! asked to cull, the racking that hides them from each other, the forklift, and a prefab per
//! prop so the scene can place twenty thousand of them without twenty thousand lines of RON.
//!
//! cargo run --release -p ackee_engine --example make_warehouse_assets
//!
//! The output is deterministic — the same bytes every run, on any thread count — so the parity
//! screenshots keep matching and a pack keeps its content hash.
//!
//! The props are what makes the sample a test rather than a picture. A warehouse aisle is the
//! one scene where every kind of culling has something to do at once: most of the racking is
//! behind the camera or off the sides (frustum), the near side of every crate faces away from
//! it (cones), and the aisle in front hides everything in the four aisles behind it
//! (occlusion). See [`PROPS`] for how the variety is built and `samples/warehouse_assets` for
//! how it is placed.

mod mesh;

use std::path::{Path, PathBuf};

use mesh::{Barrel, Mesh};

/// Prop variants. Three families of the same count, so a family is `index / PER_FAMILY`.
const PROPS: usize = 96;
const PER_FAMILY: usize = PROPS / 3;

/// Palette columns shared by every prop, so one texture serves them all.
const TIMBER: usize = 0;
const TIMBER_DARK: usize = 1;
const STEEL: usize = 2;
const STEEL_DARK: usize = 3;
const PAINT: usize = 4;
const PAINT_DARK: usize = 5;
const PALETTE: [[u8; 3]; 6] = [
    [166, 128, 82],  // timber
    [128, 96, 58],   // timber, in shadow
    [148, 152, 158], // galvanised steel
    [96, 100, 108],  // steel, in shadow
    [176, 86, 54],   // painted drum
    [120, 54, 34],   // painted drum, in shadow
];

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/warehouse_assets");
    let mut triangles = 0;
    for index in 0..PROPS {
        triangles += prop(&root, index);
    }
    triangles += rack(&root);
    triangles += forklift(&root);
    prefabs(&root);
    println!(
        "{PROPS} props, the racking and the forklift: {triangles} triangles of source geometry"
    );
}

/// One prop. The family decides the shape and the index within it the proportions, so the
/// variants are visibly different without any of them being special.
fn prop(root: &Path, index: usize) -> usize {
    let family = index / PER_FAMILY;
    let step = index % PER_FAMILY;
    // Two independent dials from one index, so width and height do not march together.
    let wide = 0.55 + 0.45 * (step % 8) as f32 / 7.0;
    let tall = 0.55 + 0.55 * (step / 8) as f32 / 3.0;
    let mut mesh = Mesh::new(&PALETTE);
    match family {
        0 => crate_prop(&mut mesh, wide, tall),
        1 => barrel_prop(&mut mesh, wide, tall, step),
        _ => bundle_prop(&mut mesh, wide, tall, step),
    }
    let name = format!("prop{index:02}");
    write(
        &root.join(format!("models/props/{name}.gltf")),
        mesh.gltf(&name, false).as_bytes(),
    );
    mesh.triangle_count()
}

/// A slatted crate: boards on every face with gaps between them, and a frame around the edges.
/// Flat faces everywhere, which is what a normal cone can cull half of.
fn crate_prop(mesh: &mut Mesh, wide: f32, tall: f32) {
    let (x, y, z) = (0.45 * wide, 0.6 * tall, 0.38 * wide);
    let frame = 0.04;
    // The four uprights and the top and bottom rails.
    for &(sx, sz) in &[(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (cx, cz) = (sx * (x - frame), sz * (z - frame));
        mesh.box_between(
            [cx - frame, 0.0, cz - frame],
            [cx + frame, 2.0 * y, cz + frame],
            TIMBER_DARK,
        );
    }
    for &rail in &[frame, 2.0 * y - frame] {
        mesh.box_between([-x, rail - frame, -z], [x, rail + frame, z], TIMBER_DARK);
    }
    // Slats up each of the four sides: boards with air between them.
    let slats = 7;
    for slat in 0..slats {
        let low = 2.0 * y * (slat as f32 + 0.35) / slats as f32;
        let high = 2.0 * y * (slat as f32 + 0.95) / slats as f32;
        mesh.box_between([-x, low, z - frame], [x, high, z], TIMBER);
        mesh.box_between([-x, low, -z], [x, high, -z + frame], TIMBER);
        mesh.box_between([x - frame, low, -z], [x, high, z], TIMBER);
        mesh.box_between([-x, low, -z], [-x + frame, high, z], TIMBER);
    }
    // A lid, so the top is not a hole.
    mesh.box_between([-x, 2.0 * y - frame * 2.0, -z], [x, 2.0 * y, z], TIMBER);
}

/// A barrel or a drum: a bulging cylinder with hoops, the one round thing on the racks.
fn barrel_prop(mesh: &mut Mesh, wide: f32, tall: f32, step: usize) {
    let radius = 0.3 * wide;
    let height = 0.95 * tall;
    let painted = step.is_multiple_of(2);
    let (body, band) = if painted {
        (PAINT, PAINT_DARK)
    } else {
        (STEEL, STEEL_DARK)
    };
    mesh.barrel(
        Barrel {
            bottom: 0.0,
            top: height,
            end_radius: radius * 0.88,
            middle_radius: radius,
            sides: 64,
            rings: 14,
        },
        body,
    );
    for hoop in 0..3 {
        let y = height * (0.18 + 0.32 * hoop as f32);
        mesh.hoop(y, radius * 1.03, height * 0.018, 64, band);
    }
}

/// A bundle of pipes on a cradle: many small cylinders, which is where a mesh gets enough
/// clusters for the per-meshlet test to be worth anything.
fn bundle_prop(mesh: &mut Mesh, wide: f32, tall: f32, step: usize) {
    let length = 1.0 * wide;
    let radius = 0.05 + 0.02 * (step % 3) as f32;
    let rows = 4 + step % 3;
    let cradle = 0.06;
    mesh.box_between(
        [-length, 0.0, -0.45 * wide],
        [length, cradle, 0.45 * wide],
        TIMBER_DARK,
    );
    // Rows stacked in a pyramid, each one pipe shorter than the one below.
    let mut y = cradle + radius;
    for row in 0..rows {
        let across = rows - row;
        for pipe in 0..across {
            let z = (pipe as f32 - (across - 1) as f32 * 0.5) * radius * 2.15;
            let at = mesh.mark();
            // A pipe lies along X, so it is built upright and laid down by hand: the builder's
            // shapes are all around Y, and rotating here keeps it to one place.
            mesh.barrel(
                Barrel {
                    bottom: -length,
                    top: length,
                    end_radius: radius,
                    middle_radius: radius,
                    sides: 28,
                    rings: 1,
                },
                STEEL,
            );
            lay_along_x(mesh, at);
            mesh.translate(at, [0.0, y, z]);
        }
        y += radius * 1.85;
    }
    let _ = tall;
}

/// Turns the vertices from `from` on, which were built around Y, onto X.
fn lay_along_x(mesh: &mut Mesh, from: usize) {
    mesh.rotate_y_to_x(from);
}

/// The racking: two uprights braced together with beams, and the shelf boards between them.
/// This is what hides one aisle from the next, and the reason the fly-through is worth
/// measuring — a shelf of crates four aisles away is behind four of these.
fn rack(root: &Path) -> usize {
    let mut mesh = Mesh::new(&PALETTE);
    // The bay runs along Z, the way the aisles run, and is shallow across X: a row of them is
    // a wall down one side of an aisle, which is what hides the next aisle from this one.
    let (run, depth, height) = (RACK_RUN, RACK_DEPTH, 4.4);
    let post = 0.06;
    for &sz in &[-1.0f32, 1.0] {
        for &sx in &[-1.0f32, 1.0] {
            let (x, z) = (sx * (depth * 0.5 - post), sz * (run * 0.5 - post));
            mesh.box_between(
                [x - post, 0.0, z - post],
                [x + post, height, z + post],
                STEEL,
            );
        }
        // Bracing across the bay's depth, between the aisle-side post and the back one.
        for brace in 0..4 {
            let y = height * (0.2 + 0.2 * brace as f32);
            let z = sz * (run * 0.5 - post);
            mesh.box_between(
                [-depth * 0.5, y - post * 0.5, z - post * 0.5],
                [depth * 0.5, y + post * 0.5, z + post * 0.5],
                STEEL_DARK,
            );
        }
    }
    // Four shelves, each a board on two beams running the length of the bay.
    for shelf in 0..4 {
        let y = SHELF_BASE + SHELF_HEIGHT * shelf as f32;
        mesh.box_between(
            [-depth * 0.5, y - 0.05, -run * 0.5],
            [depth * 0.5, y, run * 0.5],
            TIMBER,
        );
        for &sx in &[-1.0f32, 1.0] {
            let x = sx * (depth * 0.5 - post);
            mesh.box_between(
                [x - post, y - 0.12, -run * 0.5],
                [x + post, y - 0.05, run * 0.5],
                STEEL_DARK,
            );
        }
    }
    write(
        &root.join("models/rack.gltf"),
        mesh.gltf("rack", false).as_bytes(),
    );
    mesh.triangle_count()
}

/// One bay of racking, in meters: how far it runs along the aisle, and how deep it is across
/// it. The `Warehouse` component in `samples/warehouse_rust` and `samples/warehouse_cpp`
/// places props with the same numbers, so the three must agree: a shelf that moved here and
/// not there would leave the crates hanging in the air.
const RACK_RUN: f32 = 4.4;
const RACK_DEPTH: f32 = 1.2;
/// Where the lowest shelf sits and how far apart they are.
const SHELF_BASE: f32 = 0.9;
const SHELF_HEIGHT: f32 = 1.05;

/// The forklift: a body, a mast, forks and four wheels. One of them drives the aisles.
fn forklift(root: &Path) -> usize {
    let mut mesh = Mesh::new(&PALETTE);
    mesh.box_between([-0.55, 0.35, -0.95], [0.55, 1.15, 0.6], PAINT);
    mesh.box_between([-0.45, 1.15, -0.85], [0.45, 1.75, -0.1], PAINT_DARK);
    for &sx in &[-1.0f32, 1.0] {
        let x = sx * 0.42;
        mesh.box_between([x - 0.05, 0.3, 0.6], [x + 0.05, 2.6, 0.72], STEEL);
        mesh.box_between([x - 0.09, 0.12, 0.72], [x + 0.09, 0.2, 1.7], STEEL_DARK);
    }
    for &(sx, sz) in &[(-1.0, -0.6), (1.0, -0.6), (-1.0, 0.45), (1.0, 0.45)] {
        let at = mesh.mark();
        mesh.barrel(
            Barrel {
                bottom: -0.09,
                top: 0.09,
                end_radius: 0.26,
                middle_radius: 0.28,
                sides: 20,
                rings: 1,
            },
            STEEL_DARK,
        );
        mesh.rotate_y_to_x(at);
        mesh.translate(at, [sx * 0.55, 0.28, sz]);
    }
    write(
        &root.join("models/forklift.gltf"),
        mesh.gltf("forklift", false).as_bytes(),
    );
    mesh.triangle_count()
}

/// A prefab per prop, plus the racking and the forklift's load. The warehouse spawns twenty
/// thousand of these from code: a scene file naming each one would be two megabytes of RON
/// saying the same thing ninety-six ways.
fn prefabs(root: &Path) {
    for index in 0..PROPS {
        let family = index / PER_FAMILY;
        let (roughness, metallic) = match family {
            0 => (0.85, 0.0),
            1 => (0.42, 0.55),
            _ => (0.35, 0.8),
        };
        let name = format!("prop{index:02}");
        let ron = format!(
            "// Warehouse prop {index}, generated by make_warehouse_assets.\n\
             (\n    \
             name: Some(\"Prop\"),\n    \
             mesh: Some(Gltf(\"models/props/{name}.gltf\")),\n    \
             material: Some((roughness: {roughness}, metallic: {metallic})),\n\
             )\n"
        );
        write(&root.join(format!("prefabs/{name}.ron")), ron.as_bytes());
    }
    write(
        &root.join("prefabs/rack.ron"),
        b"// One bay of racking, generated by make_warehouse_assets.\n\
          (\n    \
          name: Some(\"Rack\"),\n    \
          mesh: Some(Gltf(\"models/rack.gltf\")),\n    \
          material: Some((roughness: 0.55, metallic: 0.65)),\n\
          )\n",
    );
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory")).expect("make the dir");
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
}
