//! The three things standing on the island: the hut, the pier and the banner on the hut's
//! gable, plus the grass and the reeds that grow around them.
//!
//! All five are boxes and blades out of [`crate::mesh::Mesh`], coloured from a palette texture
//! a few texels wide. They are meshes rather than the engine's primitives for one reason each:
//! the hut needs a roof that overhangs, so that the cook's sky-exposure bake finds a dry floor
//! under it; the pier needs a deck on posts, so that the walk goes out over the water; and the
//! banner needs its origin at the pole rather than in the middle of the cloth, because a `sway`
//! material bends a vertex by how far it stands *above its entity's own origin* and a centred
//! quad would fly from its waist.

use crate::mesh::Mesh;

/// The palette every prop shares, by column.
pub const PLANK: usize = 0;
pub const BEAM: usize = 1;
pub const THATCH: usize = 2;
pub const CLOTH: usize = 3;
pub const BLADE: usize = 4;
pub const DRY: usize = 5;
pub const REED: usize = 6;
pub const PALETTE: [[u8; 3]; 7] = [
    [138, 112, 82], // weathered plank
    [96, 76, 56],   // frame and post
    [156, 140, 96], // thatch
    [178, 74, 62],  // the banner's cloth
    [104, 156, 72], // grass blade
    [150, 158, 86], // dry grass blade
    [126, 148, 92], // reed
];

/// The hut's footprint in metres, along X and Z. The walk goes round it and the wind zone in
/// the level shelters the strip behind it.
pub const HUT_SIZE: [f32; 2] = [4.4, 3.6];
/// Where the eaves are, in metres above the hut's own origin.
const EAVES: f32 = 2.4;
/// And the ridge.
const RIDGE: f32 = 3.5;
/// How far the roof stands out past the walls. This is the overhang that keeps the floor under
/// it dry when the cook traces the sky.
const OVERHANG: f32 = 0.55;

/// The pier's deck, in metres: half its width, its length out from the entity's origin, and how
/// thick the planks are.
pub const PIER_HALF_WIDTH: f32 = 1.2;
pub const PIER_LENGTH: f32 = 20.0;
const DECK_THICKNESS: f32 = 0.14;
/// Metres between posts, and how far under the deck they reach.
const POST_SPACING: f32 = 3.0;
const POST_DROP: f32 = 4.0;

/// The hut: four walls with a doorway in the -Z face, a frame, and a gable roof that overhangs
/// on every side. Its origin is the middle of its floor.
pub fn hut() -> Mesh {
    let mut mesh = Mesh::new(&PALETTE);
    let (hx, hz) = (HUT_SIZE[0] * 0.5, HUT_SIZE[1] * 0.5);
    const WALL: f32 = 0.12;
    // The doorway, as a gap in the -Z wall.
    const DOOR_HALF: f32 = 0.55;
    const DOOR_TOP: f32 = 2.0;

    // The two long walls.
    mesh.box_shape([-hx, 0.0, hz - WALL], [hx, EAVES, hz], PLANK);
    mesh.box_shape([-hx, 0.0, -hz], [-DOOR_HALF, EAVES, -hz + WALL], PLANK);
    mesh.box_shape([DOOR_HALF, 0.0, -hz], [hx, EAVES, -hz + WALL], PLANK);
    mesh.box_shape(
        [-DOOR_HALF, DOOR_TOP, -hz],
        [DOOR_HALF, EAVES, -hz + WALL],
        BEAM,
    );
    // And the two ends.
    mesh.box_shape([-hx, 0.0, -hz], [-hx + WALL, EAVES, hz], PLANK);
    mesh.box_shape([hx - WALL, 0.0, -hz], [hx, EAVES, hz], PLANK);
    // The gable triangles that fill the ends up to the ridge, each written twice so the hut can
    // be drawn from one side. That is not a saving, it is a fix: a double-sided material puts
    // back faces into the shadow pass with their normals flipped, and the hut came back with a
    // blocky acne smear across the wall the sun was on.
    for side in [-1.0f32, 1.0] {
        let x = side * (hx - WALL * 0.5);
        mesh.triangle([[x, EAVES, -hz], [x, EAVES, hz], [x, RIDGE, 0.0]], PLANK);
        mesh.triangle([[x, EAVES, hz], [x, EAVES, -hz], [x, RIDGE, 0.0]], PLANK);
    }
    // A floor, so the dry ground under the roof has something to be dry on.
    mesh.box_shape([-hx, 0.0, -hz], [hx, 0.08, hz], PLANK);

    // The roof: two slanted slabs from the ridge down past the eaves, closed on all six faces so
    // the sky-exposure tracer cannot slip an edge ray through and find the floor open to the sky.
    let run = hz + OVERHANG;
    let wide = hx + OVERHANG;
    for side in [-1.0f32, 1.0] {
        mesh.slab(
            [
                [-wide, RIDGE, 0.0],
                [wide, RIDGE, 0.0],
                [wide, EAVES, side * run],
                [-wide, EAVES, side * run],
            ],
            0.16,
            THATCH,
        );
    }
    mesh
}

/// The pier: a deck of planks running along +Z from the entity's origin, on posts. Its origin
/// is the landward end of the deck, at the deck's own height.
pub fn pier() -> Mesh {
    let mut mesh = Mesh::new(&PALETTE);
    let half = PIER_HALF_WIDTH;
    // The deck, one plank every 0.5 m with a hair of a gap between them.
    let planks = (PIER_LENGTH / 0.5).round() as u32;
    for i in 0..planks {
        let z0 = i as f32 * 0.5 + 0.03;
        let z1 = z0 + 0.44;
        mesh.box_shape([-half, -DECK_THICKNESS, z0], [half, 0.0, z1], PLANK);
    }
    // The two stringers under it, and the posts.
    for side in [-1.0f32, 1.0] {
        let x = side * (half - 0.1);
        mesh.box_shape(
            [x - 0.08, -DECK_THICKNESS - 0.18, 0.0],
            [x + 0.08, -DECK_THICKNESS, PIER_LENGTH],
            BEAM,
        );
    }
    let posts = (PIER_LENGTH / POST_SPACING).floor() as u32;
    for i in 0..=posts {
        let z = i as f32 * POST_SPACING;
        for side in [-1.0f32, 1.0] {
            let x = side * (half - 0.1);
            mesh.box_shape(
                [x - 0.11, -POST_DROP, z - 0.11],
                [x + 0.11, -DECK_THICKNESS - 0.18, z + 0.11],
                BEAM,
            );
        }
    }
    mesh
}

/// The banner: a cloth in the XZ-facing plane whose bottom edge sits on the entity's origin, so
/// a `sway` material bends the top of it and leaves the bottom on the pole.
pub fn banner() -> Mesh {
    let mut mesh = Mesh::new(&PALETTE);
    const WIDTH: f32 = 1.5;
    const HEIGHT: f32 = 0.9;
    // A pole, from the origin up past the cloth.
    mesh.box_shape([-0.04, 0.0, -0.04], [0.04, HEIGHT + 0.25, 0.04], BEAM);
    // And the cloth, hanging off it along +X. It is one quad: the sway is what bends it, and a
    // quad bends as far as its corners do.
    mesh.quad(
        [
            [0.04, 0.0, 0.0],
            [WIDTH, 0.0, 0.0],
            [WIDTH, HEIGHT, 0.0],
            [0.04, HEIGHT, 0.0],
        ],
        CLOTH,
    );
    mesh
}

/// A tuft of grass, and the cheaper one for the distance.
pub fn grass() -> (Mesh, Mesh) {
    let mut near = Mesh::new(&PALETTE);
    for (i, (angle, height)) in [(0.0, 0.40), (2.1, 0.32), (4.3, 0.36), (5.6, 0.26)]
        .into_iter()
        .enumerate()
    {
        let direction = [f32::cos(angle), f32::sin(angle)];
        let colour = if i % 3 == 2 { DRY } else { BLADE };
        near.blade(direction, 0.055, height, 0.11, colour);
    }
    let mut far = Mesh::new(&PALETTE);
    far.blade([1.0, 0.0], 0.075, 0.34, 0.09, BLADE);
    far.blade([0.0, 1.0], 0.075, 0.28, 0.09, DRY);
    (near, far)
}

/// A clump of reeds for the shore: taller and thinner than grass, and all one colour.
pub fn reeds() -> (Mesh, Mesh) {
    let mut near = Mesh::new(&PALETTE);
    for (angle, height) in [
        (0.4, 1.15),
        (1.9, 0.95),
        (3.3, 1.30),
        (4.9, 1.05),
        (6.0, 0.85),
    ] {
        let direction = [f32::cos(angle), f32::sin(angle)];
        near.blade(direction, 0.035, height, 0.22, REED);
    }
    let mut far = Mesh::new(&PALETTE);
    far.blade([1.0, 0.0], 0.05, 1.10, 0.2, REED);
    far.blade([0.0, 1.0], 0.05, 0.92, 0.2, REED);
    (near, far)
}
