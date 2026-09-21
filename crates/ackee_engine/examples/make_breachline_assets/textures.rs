//! Every surface in Breachline, drawn from noise and a few hundred shapes.
//!
//! The ship's own look is borrowed from Dead Space and Alien: Isolation - painted panels with
//! seams and rivets, grime that runs downwards, bare metal where edges have worn, hazard stripes
//! wherever something moves. The ten levels then take that apart: a wreck in vacuum, a foundry, a
//! biodome, a spire, a dreadnought, a machine nexus, and the ground of four dead worlds.
//!
//! Two recipes do most of the work, because a level is not made distinct by a different algorithm
//! but by a different palette and a different kind of neglect:
//!
//! * [`Panel`] is a painted plate - a layout of seams, what fastens it down, and how much wear,
//!   grime, soot, rust, moss and heat have happened to it since.
//! * [`Ground`] is a natural surface - rock, ash, basalt, snow, ice and soil - built from strata,
//!   cell networks and scatter rather than from straight lines, since nothing outdoors has any.
//!
//! The rest are specials: the deck, the ceiling and the container of the original ship, the kit
//! sheet that a dozen models share, lava, grating, the decals and the sky.
//!
//! Every tiling set is [`SIZE`] square and covers [`TILE_METRES`], so a level that gives its boxes
//! UVs in metres gets the same density of detail everywhere.

use std::path::Path;

use ::image::{Rgb, Rgba, RgbaImage};

use crate::image::{
    Anchor, Canvas, Gray, byte, cells as cellular, clouds, colour, normal_map, orm, random,
    save_hdr, save_rgb, save_rgba, shade, srgb_byte, text,
};
use crate::kit_sheet::{KIT_METRES, KIT_SIZE, KIT_STRIPS, strip_rows};

/// How much of the ship, or of a world, one tile of a tiling set covers.
pub const TILE_METRES: f32 = 2.0;

/// The side of every tiling texture, in pixels.
const SIZE: usize = 1024;

/// Writes every texture, decal and the skybox under `assets`. Returns how many files.
///
/// The signs are not here: a level knows what its own doors say, and calls [`write_sign`].
pub fn write_all(assets: &Path) -> usize {
    let textures = assets.join("textures");
    let decals = assets.join("decals");
    let mut files = 0;
    files += make_deck(&textures);
    files += make_ceiling(&textures);
    files += make_container(&textures);
    files += make_kit(&textures);
    for style in &PANELS {
        files += make_panel(&textures, style);
    }
    for style in &GROUNDS {
        files += make_ground(&textures, style);
    }
    files += make_lava(&textures);
    files += make_grate(&textures);
    files += make_decals(&decals);
    files += make_sky(&textures);
    files
}

// ----- Shorthands --------------------------------------------------------------------------------

/// Multi-octave noise at the size everything here is drawn at.
fn cloud(seed: u64, cells: usize, octaves: u32) -> Gray {
    clouds(seed, SIZE, SIZE, cells, octaves, (1, 1))
}

/// The same, pulled out into streaks: `(1, 12)` runs down a wall, `(16, 1)` drags sideways.
fn streaked(seed: u64, cells: usize, octaves: u32, stretch: (usize, usize)) -> Gray {
    clouds(seed, SIZE, SIZE, cells, octaves, stretch)
}

/// Noise folded about its middle, which turns blobs into the filaments a root or a vein runs in.
fn ridged(field: &Gray) -> Gray {
    field.map(|v| 1.0 - (2.0 * v - 1.0).abs())
}

/// Round things thrown about at random: pebbles, bubbles, leaf litter, bolts.
///
/// Drawn on a canvas in pixels, which wraps, so one that lands on an edge arrives on the far one.
fn scatter(seed: u64, count: usize, radius: (f32, f32), fade: bool) -> Gray {
    let mut canvas = Canvas::pixels(SIZE, SIZE);
    for index in 0..count as u64 {
        let size = radius.0 + (radius.1 - radius.0) * random(seed, index, 2);
        canvas.disc(
            random(seed, index, 0) * SIZE as f32,
            random(seed, index, 1) * SIZE as f32,
            size,
            if fade {
                0.35 + 0.65 * random(seed, index, 3)
            } else {
                1.0
            },
        );
    }
    canvas.done()
}

/// Everything a material is written from. `relief` is how hard the normals are read out of the
/// height, which is the one dial that decides whether a surface looks pressed or carved.
struct Material {
    colour: ::image::RgbImage,
    height: Gray,
    relief: f32,
    occlusion: Gray,
    roughness: Gray,
    metallic: Gray,
}

fn write_set(textures: &Path, name: &str, made: Material) -> usize {
    save_rgb(&made.colour, &textures.join(format!("{name}_color.png")));
    save_rgb(
        &normal_map(&made.height, made.relief),
        &textures.join(format!("{name}_normal.png")),
    );
    save_rgb(
        &orm(&made.occlusion, &made.roughness, &made.metallic),
        &textures.join(format!("{name}_orm.png")),
    );
    3
}

/// The side the ground family is written at. It is drawn at [`SIZE`] like everything else, so
/// that its recipes are in the same pixels as the panels', and halved on the way out: rock and
/// snow are all fine grain, which a PNG cannot squeeze, and at full size the six of them were
/// more bytes than everything else in the sample together. Spread over a terrain at five to
/// nine metres a repeat, or a cave wall at two, half is still sixty pixels a metre and up.
const GROUND_SIZE: u32 = 512;

/// [`write_set`] at [`GROUND_SIZE`]. The normals are made at full size and then shrunk, not made
/// from a shrunken height, so that the relief is what the recipe asked for; shrinking averages
/// them, and an average of unit vectors is not one, so they are made unit again.
fn write_ground_set(textures: &Path, name: &str, made: Material) -> usize {
    use ::image::imageops::{FilterType, resize};
    let small =
        |image: &::image::RgbImage| resize(image, GROUND_SIZE, GROUND_SIZE, FilterType::Triangle);
    save_rgb(
        &small(&made.colour),
        &textures.join(format!("{name}_color.png")),
    );
    let mut normals = small(&normal_map(&made.height, made.relief));
    for pixel in normals.pixels_mut() {
        let v = pixel.0.map(|c| f32::from(c) / 127.5 - 1.0);
        let long = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-4);
        pixel.0 = v.map(|c| ((c / long + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8);
    }
    save_rgb(&normals, &textures.join(format!("{name}_normal.png")));
    save_rgb(
        &small(&orm(&made.occlusion, &made.roughness, &made.metallic)),
        &textures.join(format!("{name}_orm.png")),
    );
    3
}

/// Occlusion read out of a height field: how far below its own neighbourhood a pixel sits. It is
/// the one shading cue that survives on a surface with no geometry in it at all.
fn cavity(height: &Gray, reach: f32, strength: f32) -> Gray {
    let wide = height.blur(reach);
    height.zip(&wide, |near, far| {
        (1.0 - (far - near) * strength).clamp(0.0, 1.0)
    })
}

// ----- The ship's own surfaces -------------------------------------------------------------------

/// The two things that make a painted panel look used. `seams` is a mask of where panels meet.
///
/// Wear is paint gone from the edges, in patches; grime gathers in the seams and runs down.
fn wear_and_grime(seed: u64, seams: &Gray, streak_cells: usize) -> (Gray, Gray) {
    let edges = seams.blur(5.0);
    let patches = cloud(seed, 6, 5).levels(0.42, 0.62);
    let wear = edges.zip(&patches, |e, p| e * 2.2 * p).levels(0.25, 0.5);
    let streaks = streaked(seed + 1, streak_cells, 3, (1, 12));
    let broad = cloud(seed + 2, 3, 4);
    let grime = Gray::from_fn(SIZE, SIZE, |x, y| {
        let s = streaks.at(x, y);
        (edges.at(x, y) * 1.2 + s * s * s * 0.8).min(1.0) * (0.3 + 0.7 * broad.at(x, y))
    });
    (wear, grime)
}

/// Deck plates a metre square: sealed seams, a screw at each corner, the scuffs of boots.
///
/// Coated and fairly glossy, because the deck is where the ship's reflections are; the seams and
/// the scuffs are what break the mirror up.
fn make_deck(textures: &Path) -> usize {
    let (mut seams, mut screws, mut tread) = (
        Canvas::metres(SIZE, TILE_METRES),
        Canvas::metres(SIZE, TILE_METRES),
        Canvas::metres(SIZE, TILE_METRES),
    );
    for i in 0..3 {
        let at = i as f32;
        seams.line(at, 0.0, at, 2.0, 0.022, 1.0);
        seams.line(0.0, at, 2.0, at, 0.022, 1.0);
    }
    for x in [0.0, 1.0] {
        for y in [0.0, 1.0] {
            for (dx, dy) in [(0.09, 0.09), (0.91, 0.09), (0.09, 0.91), (0.91, 0.91)] {
                screws.disc(x + dx, y + dy, 0.02, 1.0);
            }
            // A strip of raised tread across the middle of each plate.
            for k in 0..9 {
                let tx = x + 0.2 + k as f32 * 0.075;
                tread.rounded(tx, y + 0.3, tx + 0.03, y + 0.7, 0.012, 1.0);
            }
        }
    }
    let (seams, screws, tread) = (seams.done(), screws.softened(0.6), tread.softened(0.8));

    let scratches = streaked(11, 64, 3, (16, 1)).levels(0.55, 0.8);
    let scuffs = cloud(12, 5, 5).levels(0.5, 0.75);
    let (wear, grime) = wear_and_grime(13, &seams, 6);
    let soft_seams = seams.blur(1.2);
    let grain = cloud(14, 96, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 - soft_seams.at(x, y) * 0.5 + screws.at(x, y) * 0.12 + tread.at(x, y) * 0.2
            - scratches.at(x, y) * 0.008
            + grain.at(x, y) * 0.004
    });
    let bright = wear.zip(&tread, |w, t| w.max(t * 0.6));
    let base = colour(
        SIZE,
        SIZE,
        [0.17, 0.18, 0.2],
        &[
            ([0.11, 0.115, 0.125], &scuffs),
            ([0.3, 0.31, 0.33], &bright),
            ([0.02, 0.02, 0.022], &seams),
        ],
    );
    let base = shade(&base, &grime.map(|g| 1.0 - g * 0.45));
    // Kept within a narrow range but for the seams. The deck is traced for reflections up to a
    // roughness and not past it, and a roughness that swung across that line would cut every
    // reflection into the shape of the scuffs.
    let roughness = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.34
            + scratches.at(x, y) * 0.06
            + scuffs.at(x, y) * 0.1
            + grime.at(x, y) * 0.12
            + seams.at(x, y) * 0.6)
            .min(1.0)
    });
    let occlusion = seams.blur(3.0).map(|s| 1.0 - s * 0.6);
    let metallic = wear.zip(&tread, |w, t| (0.35 + w * 0.6 + t * 0.4).min(1.0));
    write_set(
        textures,
        "deck",
        Material {
            colour: base,
            height,
            relief: 6.0,
            occlusion,
            roughness,
            metallic,
        },
    )
}

/// Dark ceiling panels, every other one a grille of slots.
fn make_ceiling(textures: &Path) -> usize {
    let (mut seams, mut slots) = (
        Canvas::metres(SIZE, TILE_METRES),
        Canvas::metres(SIZE, TILE_METRES),
    );
    for i in 0..3 {
        let at = i as f32;
        seams.line(at, 0.0, at, 2.0, 0.03, 1.0);
        seams.line(0.0, at, 2.0, at, 0.03, 1.0);
    }
    for (x, y) in [(0.0, 0.0), (1.0, 1.0)] {
        for k in 0..10 {
            let sy = y + 0.14 + k as f32 * 0.075;
            slots.rounded(x + 0.14, sy, x + 0.86, sy + 0.035, 0.015, 1.0);
        }
    }
    let (seams, slots) = (seams.done(), slots.softened(0.8));
    let (wear, grime) = wear_and_grime(31, &seams, 5);
    let soft_seams = seams.blur(1.5);
    let grain = cloud(32, 96, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 - soft_seams.at(x, y) * 0.4 - slots.at(x, y) * 0.35 + grain.at(x, y) * 0.015
    });
    let dark = seams.zip(&slots, |a, b| a.max(b));
    let base = colour(
        SIZE,
        SIZE,
        [0.2, 0.21, 0.23],
        &[([0.36, 0.37, 0.4], &wear), ([0.015, 0.015, 0.018], &dark)],
    );
    let base = shade(&base, &grime.map(|g| 1.0 - g * 0.4));
    let roughness = grime.zip(&wear, |g, w| (0.72 + g * 0.2 - w * 0.2).min(1.0));
    let (wide_seams, wide_slots) = (seams.blur(3.0), slots.blur(2.0));
    let occlusion = Gray::from_fn(SIZE, SIZE, |x, y| {
        1.0 - wide_seams.at(x, y) * 0.5 - wide_slots.at(x, y) * 0.6
    });
    write_set(
        textures,
        "ceiling",
        Material {
            colour: base,
            height,
            relief: 5.0,
            occlusion,
            roughness,
            metallic: wear.map(|w| 0.2 + w * 0.7),
        },
    )
}

/// The side of a shipping container: corrugated steel, white paint for the level to tint,
/// chipped at the ribs and rusting from the bottom up.
fn make_container(textures: &Path) -> usize {
    let mut ribs = Canvas::metres(SIZE, TILE_METRES);
    for k in 0..10 {
        let x = k as f32 * 0.2;
        ribs.rect(x + 0.02, 0.0, x + 0.07, 2.0, 1.0);
    }
    let corrugation = ribs.softened(3.0);
    // Where the corrugation turns is where a forklift finds it: the gradient of the rib profile.
    let edges = Gray::from_fn(SIZE, SIZE, |x, y| {
        let (x, y) = (x as isize, y as isize);
        let gx = corrugation.wrapped(x + 1, y) - corrugation.wrapped(x - 1, y);
        let gy = corrugation.wrapped(x, y + 1) - corrugation.wrapped(x, y - 1);
        (gx * gx + gy * gy).sqrt() * 2.5
    })
    .blur(1.5);
    let patches = cloud(41, 10, 5).levels(0.45, 0.65);
    let chips = edges.zip(&patches, |e, p| e * 3.0 * p).levels(0.3, 0.55);
    // Rust: patchy, and thicker towards the deck.
    let blooms = cloud(42, 6, 6);
    let rust = Gray::from_fn(SIZE, SIZE, |x, y| {
        let rise = y as f32 / SIZE as f32;
        blooms.at(x, y) * (0.2 + 1.3 * rise.powi(4))
    })
    .levels(0.4, 0.75);
    let streaks = streaked(43, 40, 3, (1, 14));
    let grain = cloud(44, 128, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + corrugation.at(x, y) * 0.45 - chips.at(x, y) * 0.03 + grain.at(x, y) * 0.012
    });
    let base = colour(
        SIZE,
        SIZE,
        [0.8, 0.8, 0.8],
        &[
            ([0.28, 0.27, 0.27], &chips),
            ([0.3, 0.13, 0.06], &rust.map(|r| r * 0.85)),
        ],
    );
    let base = shade(&base, &streaks.map(|s| 1.0 - s * s * 0.25));
    let roughness = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.55 + rust.at(x, y) * 0.4 + streaks.at(x, y) * 0.15 - chips.at(x, y) * 0.15).min(1.0)
    });
    let metallic = chips.zip(&rust, |k, r| (0.3 + k * 0.6).min(1.0) * (1.0 - r * 0.8));
    write_set(
        textures,
        "container",
        Material {
            colour: base,
            height,
            relief: 3.0,
            occlusion: corrugation.map(|c| 0.75 + c * 0.25),
            roughness,
            metallic,
        },
    )
}

// ----- The panel family --------------------------------------------------------------------------

/// How a set of plates is cut up and what holds it on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Two courses: big riveted plates below, narrower ones above, every other one louvred.
    Courses,
    /// A metre grid of cast plates with a rivet every ten centimetres along every seam.
    Cast,
    /// Half-metre columns the full height, fine seams, a fastener at each end.
    Columns,
    /// Large sheets with hairline seams and a flush fastener in each corner.
    Sheet,
    /// A grid cut across by diagonals, bolted down heavily.
    Angular,
    /// Large plates with circuit traces etched over them.
    Circuit,
}

/// What a layout draws: where plates meet, what is recessed, what fastens it, what is cut through,
/// and a tone per plate, because two plates off the same press never took the paint alike.
struct Furniture {
    seams: Gray,
    recess: Gray,
    studs: Gray,
    slots: Gray,
    plates: Gray,
    traces: Gray,
}

fn furniture(layout: Layout) -> Furniture {
    let mut seams = Canvas::metres(SIZE, TILE_METRES);
    let mut recess = Canvas::metres(SIZE, TILE_METRES);
    let mut studs = Canvas::metres(SIZE, TILE_METRES);
    let mut slots = Canvas::metres(SIZE, TILE_METRES);
    let mut plates = Canvas::metres(SIZE, TILE_METRES);
    let tone = |index: u64| 0.2 + 0.8 * random(0x9a7f, index, 0);
    // How far each is softened: a recess is a bevel, a stud is a dome, a louvre is a cut.
    let mut soften = (2.5, 0.7, 0.8);
    match layout {
        Layout::Courses => {
            for y in [0.0, 1.0, 2.0] {
                seams.line(0.0, y, 2.0, y, 0.02, 1.0);
            }
            for x in [0.0, 1.0, 2.0] {
                seams.line(x, 1.0, x, 2.0, 0.02, 1.0);
            }
            for x in [0.0, 0.5, 1.0, 1.5, 2.0] {
                seams.line(x, 0.0, x, 1.0, 0.016, 1.0);
            }
            for (index, x) in [0.0, 1.0].into_iter().enumerate() {
                plates.rect(x + 0.012, 1.012, x + 0.988, 1.988, tone(index as u64));
                recess.rounded(x + 0.12, 1.12, x + 0.88, 1.88, 0.07, 1.0);
                for k in 0..6 {
                    for y in [1.06, 1.94] {
                        studs.disc(x + 0.1 + k as f32 * 0.16, y, 0.013, 1.0);
                    }
                }
                for k in 0..5 {
                    for dx in [0.05, 0.95] {
                        studs.disc(x + dx, 1.18 + k as f32 * 0.16, 0.013, 1.0);
                    }
                }
            }
            for (k, x) in [0.0, 0.5, 1.0, 1.5].into_iter().enumerate() {
                plates.rect(x + 0.01, 0.012, x + 0.49, 0.988, tone(10 + k as u64));
                for y in [0.06, 0.94] {
                    for dx in [0.06, 0.44] {
                        studs.disc(x + dx, y, 0.011, 1.0);
                    }
                }
                if k % 2 == 1 {
                    for row in 0..8 {
                        let sy = 0.2 + row as f32 * 0.08;
                        slots.rounded(x + 0.1, sy, x + 0.4, sy + 0.035, 0.015, 1.0);
                    }
                }
            }
        }
        Layout::Cast => {
            // Plates a metre square, and the iron between them is proud rather than sunk.
            for at in [0.0, 1.0, 2.0] {
                seams.line(at, 0.0, at, 2.0, 0.034, 1.0);
                seams.line(0.0, at, 2.0, at, 0.034, 1.0);
            }
            for (index, (px, py)) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .into_iter()
                .enumerate()
            {
                plates.rect(
                    px + 0.02,
                    py + 0.02,
                    px + 0.98,
                    py + 0.98,
                    tone(20 + index as u64),
                );
                recess.rounded(px + 0.14, py + 0.14, px + 0.86, py + 0.86, 0.04, 1.0);
                for k in 0..9 {
                    let along = px + 0.1 + k as f32 * 0.1;
                    studs.disc(along, py + 0.055, 0.019, 1.0);
                    studs.disc(along, py + 0.945, 0.019, 1.0);
                    let down = py + 0.1 + k as f32 * 0.1;
                    studs.disc(px + 0.055, down, 0.019, 1.0);
                    studs.disc(px + 0.945, down, 0.019, 1.0);
                }
            }
            soften = (3.5, 1.1, 0.8);
        }
        Layout::Columns => {
            // Clean-room cladding: tall narrow boards, one joint round the middle.
            for k in 0..4u64 {
                let x = k as f32 * 0.5;
                seams.line(x, 0.0, x, 2.0, 0.012, 1.0);
                plates.rect(x + 0.02, 0.02, x + 0.48, 0.98, tone(30 + k));
                plates.rect(x + 0.02, 1.02, x + 0.48, 1.98, tone(34 + k));
                recess.rounded(x + 0.03, 0.03, x + 0.47, 0.97, 0.025, 1.0);
                recess.rounded(x + 0.03, 1.03, x + 0.47, 1.97, 0.025, 1.0);
                for y in [0.07, 0.93, 1.07, 1.93] {
                    studs.disc(x + 0.25, y, 0.009, 1.0);
                }
            }
            for y in [0.0, 1.0] {
                seams.line(0.0, y, 2.0, y, 0.014, 1.0);
            }
            soften = (2.0, 0.5, 0.8);
        }
        Layout::Sheet => {
            // Composite: the joints are a hairline and there is almost nothing holding it on.
            for k in 0..3 {
                seams.line(k as f32 * 0.6667, 0.0, k as f32 * 0.6667, 2.0, 0.005, 1.0);
            }
            seams.line(0.0, 1.0, 2.0, 1.0, 0.005, 1.0);
            for k in 0..3u64 {
                let x = k as f32 * 0.6667;
                plates.rect(x + 0.01, 0.01, x + 0.657, 0.99, tone(40 + k));
                plates.rect(x + 0.01, 1.01, x + 0.657, 1.99, tone(43 + k));
                recess.rounded(x + 0.02, 0.02, x + 0.6467, 0.98, 0.015, 1.0);
                recess.rounded(x + 0.02, 1.02, x + 0.6467, 1.98, 0.015, 1.0);
                for y in [0.09, 0.91, 1.09, 1.91] {
                    studs.disc(x + 0.33, y, 0.007, 1.0);
                }
            }
            soften = (4.0, 0.6, 0.8);
        }
        Layout::Angular => {
            for at in [0.0, 1.0, 2.0] {
                seams.line(at, 0.0, at, 2.0, 0.022, 1.0);
                seams.line(0.0, at, 2.0, at, 0.022, 1.0);
            }
            // Two long cuts across the whole tile at forty-five degrees. Their slope is one and
            // the tile is square, so each leaves an edge exactly where it re-enters the opposite
            // one: a single line that tiles, rather than four that meet in the middle.
            seams.line(-0.4, 0.1, 2.4, 2.9, 0.026, 1.0);
            seams.line(-0.4, 1.9, 2.4, -0.9, 0.026, 1.0);
            // Every plate loses the same corner, and the triangle left behind is recessed:
            // armour that was cut to fit rather than pressed.
            for (index, (px, py)) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .into_iter()
                .enumerate()
            {
                plates.rect(
                    px + 0.02,
                    py + 0.02,
                    px + 0.98,
                    py + 0.98,
                    tone(50 + index as u64),
                );
                seams.line(px + 0.4, py, px, py + 0.4, 0.02, 1.0);
                recess.polygon(
                    &[
                        (px + 0.35, py + 0.04),
                        (px + 0.04, py + 0.35),
                        (px + 0.04, py + 0.04),
                    ],
                    1.0,
                );
                for k in 0..5 {
                    let t = k as f32 * 0.19;
                    studs.disc(px + 0.44 + t, py + 0.055, 0.018, 1.0);
                    studs.disc(px + 0.11 + t, py + 0.945, 0.018, 1.0);
                    studs.disc(px + 0.055, py + 0.44 + t, 0.018, 1.0);
                    studs.disc(px + 0.945, py + 0.11 + t, 0.018, 1.0);
                }
            }
            soften = (2.0, 0.9, 0.8);
        }
        Layout::Circuit => {
            for at in [0.0, 1.0, 2.0] {
                seams.line(at, 0.0, at, 2.0, 0.01, 1.0);
                seams.line(0.0, at, 2.0, at, 0.01, 1.0);
            }
            for (index, (px, py)) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .into_iter()
                .enumerate()
            {
                plates.rect(
                    px + 0.02,
                    py + 0.02,
                    px + 0.98,
                    py + 0.98,
                    tone(60 + index as u64),
                );
                recess.rounded(px + 0.04, py + 0.04, px + 0.96, py + 0.96, 0.02, 1.0);
            }
            soften = (3.0, 0.7, 0.8);
        }
    }
    Furniture {
        seams: seams.done(),
        recess: recess.softened(soften.0),
        studs: studs.softened(soften.1),
        slots: slots.softened(soften.2),
        plates: plates.done(),
        traces: if layout == Layout::Circuit {
            circuit(0x7a1e)
        } else {
            Gray::new(SIZE, SIZE)
        },
    }
}

/// Traces etched over a glass panel: runs that turn at right angles on a ten-centimetre grid,
/// with a pad at each end. They wander off the tile and arrive back on the other side, which is
/// what makes a wall of them read as one circuit rather than as a repeated stamp.
fn circuit(seed: u64) -> Gray {
    let mut canvas = Canvas::metres(SIZE, TILE_METRES);
    let grid = 0.1;
    let (across, down) = (6u64, 5u64);
    for run in 0..across * down {
        // Started from a jittered grid rather than at random, so no quarter of the panel is left
        // bare while another turns into a knot.
        let column = (run % across) as f32 + random(seed, run, 0);
        let row = (run / across) as f32 + random(seed, run, 1);
        let mut x = (column / across as f32 * 20.0).floor() * grid;
        let mut y = (row / down as f32 * 20.0).floor() * grid;
        let mut sideways = random(seed, run, 2) < 0.5;
        let mut points = vec![(x, y)];
        for step in 0..7u64 {
            let length = (1.0 + (random(seed, run, 10 + step) * 3.99).floor()) * grid;
            let sign = if random(seed, run, 30 + step) < 0.5 {
                -1.0
            } else {
                1.0
            };
            if sideways {
                x += length * sign;
            } else {
                y += length * sign;
            }
            points.push((x, y));
            sideways = !sideways;
        }
        // Not every run is etched as deeply as its neighbour.
        let ink = 0.55 + 0.45 * random(seed, run, 3);
        canvas.polyline(&points, 0.008, ink);
        canvas.disc(points[0].0, points[0].1, 0.017, ink);
        canvas.disc(x, y, 0.017, ink);
    }
    canvas.done()
}

/// A painted-plate set: the palette, the layout, and how much has happened to it.
struct Panel {
    name: &'static str,
    layout: Layout,
    /// Linear colours: the paint, a plate's second tone, the metal under the paint, the seam.
    paint: [f32; 3],
    second: [f32; 3],
    bare: [f32; 3],
    seam: [f32; 3],
    /// Dials, 0 to 1 unless said otherwise.
    wear: f32,
    /// Paint gone in patches out in the middle of a plate rather than along its edges, which is
    /// what fire does and what rubbing does not.
    burn: f32,
    grime: f32,
    soot: f32,
    rust: f32,
    moss: f32,
    heat: f32,
    /// How far the plates themselves are bent out of true.
    dents: f32,
    /// Roughness of the clean paint and of the bare metal showing through it.
    rough: (f32, f32),
    metallic: f32,
    relief: f32,
    seed: u64,
}

const PANELS: [Panel; 7] = [
    // The ship as it was built: light grey paint over steel, two courses of plate a metre tall.
    Panel {
        name: "hull",
        layout: Layout::Courses,
        paint: [0.46, 0.48, 0.51],
        second: [0.4, 0.42, 0.45],
        bare: [0.6, 0.59, 0.56],
        seam: [0.03, 0.03, 0.035],
        wear: 1.0,
        burn: 0.0,
        grime: 1.0,
        soot: 0.0,
        rust: 0.0,
        moss: 0.0,
        heat: 0.0,
        dents: 0.12,
        rough: (0.62, 0.37),
        metallic: 0.15,
        relief: 5.0,
        seed: 21,
    },
    // The same ship after a fire in vacuum: soot blooms, plates buckled, paint burnt off to bare
    // and heat-tinted metal. Nothing rusts - there was no air left to do it with.
    Panel {
        name: "wreck",
        layout: Layout::Courses,
        paint: [0.17, 0.175, 0.185],
        second: [0.135, 0.138, 0.146],
        bare: [0.3, 0.29, 0.275],
        seam: [0.012, 0.012, 0.014],
        wear: 1.0,
        burn: 0.55,
        grime: 0.75,
        soot: 1.0,
        rust: 0.0,
        moss: 0.0,
        heat: 1.0,
        dents: 0.55,
        rough: (0.78, 0.42),
        metallic: 0.3,
        relief: 5.5,
        seed: 210,
    },
    // Cast iron, heavy rivets, and everything a furnace does to what stands next to it.
    Panel {
        name: "foundry",
        layout: Layout::Cast,
        paint: [0.075, 0.07, 0.065],
        second: [0.065, 0.061, 0.057],
        bare: [0.33, 0.31, 0.285],
        seam: [0.012, 0.01, 0.009],
        wear: 0.7,
        burn: 0.4,
        grime: 0.75,
        soot: 0.55,
        rust: 1.0,
        moss: 0.0,
        heat: 0.5,
        dents: 0.2,
        rough: (0.88, 0.58),
        metallic: 0.45,
        relief: 6.0,
        seed: 220,
    },
    // A clean room the garden got into: pale boards with algae coming out of every joint.
    Panel {
        name: "biodome",
        layout: Layout::Columns,
        paint: [0.66, 0.71, 0.65],
        second: [0.6, 0.65, 0.59],
        bare: [0.5, 0.51, 0.5],
        seam: [0.09, 0.11, 0.09],
        wear: 0.3,
        burn: 0.12,
        grime: 0.5,
        soot: 0.0,
        rust: 0.1,
        moss: 1.0,
        heat: 0.0,
        dents: 0.05,
        rough: (0.5, 0.38),
        metallic: 0.05,
        relief: 4.5,
        seed: 230,
    },
    // Composite, new, and maintained: the only surface in the game with nothing wrong with it.
    Panel {
        name: "spire",
        layout: Layout::Sheet,
        paint: [0.74, 0.755, 0.78],
        second: [0.69, 0.705, 0.73],
        bare: [0.6, 0.6, 0.62],
        seam: [0.28, 0.29, 0.31],
        wear: 0.07,
        burn: 0.0,
        grime: 0.12,
        soot: 0.0,
        rust: 0.0,
        moss: 0.0,
        heat: 0.0,
        dents: 0.03,
        rough: (0.42, 0.35),
        metallic: 0.04,
        relief: 3.5,
        seed: 240,
    },
    // Armour: near black with the red of whatever it was primed with underneath, cut at angles,
    // bolted rather than welded, and worn back to steel wherever anything has touched it.
    Panel {
        name: "dread",
        layout: Layout::Angular,
        paint: [0.07, 0.038, 0.037],
        second: [0.095, 0.048, 0.045],
        bare: [0.27, 0.27, 0.28],
        seam: [0.008, 0.005, 0.005],
        wear: 0.5,
        burn: 0.1,
        grime: 0.6,
        soot: 0.3,
        rust: 0.12,
        moss: 0.0,
        heat: 0.2,
        dents: 0.16,
        rough: (0.55, 0.4),
        metallic: 0.35,
        relief: 5.0,
        seed: 250,
    },
    // Glass over something that is thinking: black, nearly a mirror, and etched with traces the
    // level lights in whatever colour the machine is in at the time.
    Panel {
        name: "nexus",
        layout: Layout::Circuit,
        paint: [0.032, 0.034, 0.042],
        second: [0.044, 0.046, 0.056],
        bare: [0.2, 0.21, 0.23],
        seam: [0.005, 0.005, 0.006],
        wear: 0.06,
        burn: 0.0,
        grime: 0.1,
        soot: 0.0,
        rust: 0.0,
        moss: 0.0,
        heat: 0.0,
        dents: 0.02,
        rough: (0.17, 0.3),
        metallic: 0.1,
        relief: 4.0,
        seed: 260,
    },
];

fn make_panel(textures: &Path, style: &Panel) -> usize {
    let bits = furniture(style.layout);
    let seed = style.seed;
    let (raw_wear, raw_grime) = wear_and_grime(seed, &bits.seams, 48);
    let wear = raw_wear.map(|w| w * style.wear);
    let grime = raw_grime.map(|g| g * style.grime);

    // Soot: blooms so broad that they cross several plates, smeared upwards by what was left of
    // the air. What says the fire was in the room rather than in the texture.
    let bloom = cloud(seed + 5, 2, 3).levels(0.4, 0.62);
    let smear = streaked(seed + 15, 12, 4, (1, 5));
    let soot = bloom.zip(&smear, |b, s| {
        (b * 1.3 * (0.4 + 0.6 * s)).min(1.0) * style.soot
    });
    // Rust gathers low and follows the seams down.
    let blooms = cloud(seed + 6, 5, 5);
    let seam_wash = bits.seams.blur(9.0);
    let run = streaked(seed + 11, 40, 3, (1, 14));
    let rust = Gray::from_fn(SIZE, SIZE, |x, y| {
        let rise = y as f32 / SIZE as f32;
        blooms.at(x, y) * (0.5 + 0.6 * rise * rise) + seam_wash.at(x, y) * run.at(x, y) * 0.7
    })
    .levels(0.46, 0.74)
    .map(|r| r * style.rust);
    // Moss creeps out of a joint and then runs down from it, because that is where the water is.
    let damp = streaked(seed + 12, 24, 4, (1, 8));
    let creep = bits.seams.blur(22.0);
    let moss = Gray::from_fn(SIZE, SIZE, |x, y| {
        (creep.at(x, y) * 4.0 + 0.3) * (0.3 + 0.7 * damp.at(x, y))
    })
    .levels(0.22, 0.55)
    .map(|m| m * style.moss);

    let dents = cloud(seed + 8, 3, 3);
    let creases = ridged(&cloud(seed + 9, 10, 3));
    let grain = cloud(seed + 10, 128, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 - bits.seams.at(x, y) * 0.45 - bits.recess.at(x, y) * 0.1 + bits.studs.at(x, y) * 0.14
            - bits.slots.at(x, y) * 0.3
            - bits.traces.at(x, y) * 0.03
            + (dents.at(x, y) - 0.5) * style.dents
            + (creases.at(x, y) - 0.5) * style.dents * 0.8
            + grain.at(x, y) * 0.012
            - rust.at(x, y) * 0.02
    });

    // Curvature out of the finished height: what stands proud of its own neighbourhood and what
    // sits below it. A rivet's crown and a plate's lip are where the paint goes first, and the
    // bottom of a seam is where everything that is not paint ends up - so one pass over the
    // height gives the whole family its edge wear and its dirt without either being drawn.
    let soft = height.blur(2.5);
    let proud = Gray::from_fn(SIZE, SIZE, |x, y| {
        ((height.at(x, y) - soft.at(x, y)) * 11.0).clamp(0.0, 1.0)
    });
    let pit = Gray::from_fn(SIZE, SIZE, |x, y| {
        ((soft.at(x, y) - height.at(x, y)) * 11.0).clamp(0.0, 1.0)
    });
    // Paint gone: rubbed off the raised edges, and burnt off in patches out in the open.
    // Broad patches with a finer noise mixed into them before the threshold, and a narrow
    // threshold at that: paint does not fade off a plate, it flakes, and the edge of a flake is
    // ragged and sharp. Take the level too wide and the burn comes out as fog.
    let scorch = cloud(seed + 16, 4, 4).zip(&cloud(seed + 19, 22, 3), |a, b| a * 0.8 + b * 0.2);
    let patches = scorch.levels(0.55, 0.6);
    let exposed = Gray::from_fn(SIZE, SIZE, |x, y| {
        let rubbed = proud.at(x, y) * (0.3 + 0.7 * patches.at(x, y)) * 0.75 * style.wear;
        (wear.at(x, y).max(rubbed) + patches.at(x, y) * style.burn).min(1.0)
    });
    // Heat tints the bare steel itself, straw where it was hot and blue where it was hotter, in
    // blotches of its own. What is still painted kept its colour, so the tint is gated on the
    // paint having gone rather than drawn as a rim round where it went - a rim cut from a band
    // of a smooth field comes out as a contour line on a map, and steel does not do that.
    let hot = cloud(seed + 7, 8, 4);
    let straw = hot
        .levels(0.46, 0.6)
        .zip(&exposed, |h, b| h * b * style.heat);
    let blued = hot
        .levels(0.62, 0.76)
        .zip(&exposed, |h, b| h * b * style.heat);

    let cut = bits.seams.zip(&bits.slots, |a, b| a.max(b));
    let base = colour(
        SIZE,
        SIZE,
        style.paint,
        &[
            (style.second, &bits.recess),
            (style.bare, &exposed),
            ([0.24, 0.165, 0.05], &straw),
            ([0.05, 0.065, 0.15], &blued),
            ([0.3, 0.13, 0.06], &rust.map(|r| r * 0.85)),
            ([0.12, 0.2, 0.09], &moss),
            ([0.32, 0.36, 0.42], &bits.traces),
            ([0.022, 0.02, 0.019], &soot),
            (style.seam, &cut),
        ],
    );
    // Everything that darkens rather than recolours, in one multiply: the grime, the dirt that
    // curvature says has collected, how this plate took the paint, and the paint's own mottle.
    let mottle = cloud(seed + 14, 6, 4);
    let speck = cloud(seed + 17, 220, 2);
    let base = shade(
        &base,
        &Gray::from_fn(SIZE, SIZE, |x, y| {
            (1.0 - grime.at(x, y) * 0.5)
                * (1.0 - pit.at(x, y) * 0.3)
                * (0.9 + 0.2 * mottle.at(x, y))
                * (0.9 + 0.2 * bits.plates.at(x, y))
                * (0.95 + 0.1 * speck.at(x, y))
        }),
    );

    let clean = style.rough.0;
    let metal_rough = style.rough.1;
    let broad = cloud(seed + 13, 16, 3);
    let roughness = Gray::from_fn(SIZE, SIZE, |x, y| {
        let w = exposed.at(x, y);
        (clean
            + (metal_rough - clean) * w
            + grime.at(x, y) * 0.28
            + rust.at(x, y) * 0.35
            + soot.at(x, y) * 0.22
            + moss.at(x, y) * 0.2
            + bits.traces.at(x, y) * 0.35
            + cut.at(x, y) * 0.35
            + pit.at(x, y) * 0.06
            + (broad.at(x, y) - 0.5) * 0.1)
            .clamp(0.04, 1.0)
    });
    let wide_cut = cut.blur(3.0);
    let wide_recess = bits.recess.blur(2.0);
    let occlusion = Gray::from_fn(SIZE, SIZE, |x, y| {
        (1.0 - wide_cut.at(x, y) * 0.55
            - wide_recess.at(x, y) * 0.12
            - pit.at(x, y) * 0.2
            - soot.at(x, y) * 0.2
            - moss.at(x, y) * 0.25)
            .clamp(0.0, 1.0)
    });
    let metallic = Gray::from_fn(SIZE, SIZE, |x, y| {
        ((style.metallic + exposed.at(x, y) * 0.85).min(1.0)
            * (1.0 - rust.at(x, y) * 0.8)
            * (1.0 - moss.at(x, y) * 0.9)
            * (1.0 - soot.at(x, y) * 0.5))
            .clamp(0.0, 1.0)
    });

    let mut files = write_set(
        textures,
        style.name,
        Material {
            colour: base,
            height,
            relief: style.relief,
            occlusion,
            roughness,
            metallic,
        },
    );
    if style.layout == Layout::Circuit {
        // White traces on black: the level multiplies this by whatever the machine is feeling.
        let glow = bits.traces.blur(0.8);
        save_rgb(
            &colour(SIZE, SIZE, [0.0, 0.0, 0.0], &[([1.0, 1.0, 1.0], &glow)]),
            &textures.join(format!("{}_emissive.png", style.name)),
        );
        files += 1;
    }
    files
}

// ----- The ground family -------------------------------------------------------------------------

/// How a natural surface is put together. No straight lines anywhere in here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// Bedded rock: wavy layers, faceted between them, cracked along them.
    Strata,
    /// Volcanic sand: dunes, wind ripples and pebbles.
    Ash,
    /// Cooled lava: a polygonal network of columns.
    Basalt,
    /// Snow: drifts and ripples, crusted in places and powder in others.
    Snow,
    /// Ice: a crack network, trapped bubbles, and almost no roughness.
    Ice,
    /// Loam: clumps, roots and what fell off the trees.
    Loam,
}

/// A natural set: three tones and a way of arranging them.
struct Ground {
    name: &'static str,
    form: Form,
    /// Linear colours: the shadowed low, the lit high, and the one thing that is not either.
    low: [f32; 3],
    high: [f32; 3],
    accent: [f32; 3],
    /// Roughness at the low end of the surface and at the high end of it.
    rough: (f32, f32),
    relief: f32,
    seed: u64,
}

const GROUNDS: [Ground; 6] = [
    Ground {
        name: "rock",
        form: Form::Strata,
        low: [0.055, 0.048, 0.04],
        high: [0.21, 0.185, 0.155],
        accent: [0.015, 0.013, 0.011],
        rough: (0.78, 0.95),
        relief: 9.0,
        seed: 310,
    },
    Ground {
        name: "regolith",
        form: Form::Ash,
        low: [0.042, 0.039, 0.037],
        high: [0.15, 0.142, 0.132],
        accent: [0.026, 0.024, 0.023],
        rough: (0.88, 0.98),
        relief: 7.0,
        seed: 320,
    },
    Ground {
        name: "basalt",
        form: Form::Basalt,
        low: [0.016, 0.016, 0.017],
        high: [0.062, 0.06, 0.059],
        accent: [0.035, 0.022, 0.016],
        rough: (0.62, 0.9),
        relief: 10.0,
        seed: 330,
    },
    Ground {
        name: "snow",
        form: Form::Snow,
        low: [0.47, 0.54, 0.7],
        high: [0.86, 0.9, 0.97],
        accent: [0.6, 0.72, 0.92],
        rough: (0.24, 0.72),
        relief: 6.0,
        seed: 340,
    },
    Ground {
        name: "ice",
        form: Form::Ice,
        low: [0.07, 0.15, 0.22],
        high: [0.44, 0.62, 0.72],
        accent: [0.82, 0.9, 0.94],
        rough: (0.08, 0.25),
        relief: 8.0,
        seed: 350,
    },
    Ground {
        name: "soil",
        form: Form::Loam,
        low: [0.018, 0.014, 0.009],
        high: [0.055, 0.042, 0.03],
        accent: [0.085, 0.048, 0.022],
        rough: (0.82, 0.96),
        relief: 8.0,
        seed: 360,
    },
];

/// What a form produces: a height, how far along the low-to-high tone each pixel is, where the
/// accent colour shows, and how rough it is over and above the set's own range.
struct Surface {
    height: Gray,
    tone: Gray,
    accent: Gray,
    gloss: Gray,
}

fn make_ground(textures: &Path, style: &Ground) -> usize {
    let seed = style.seed;
    let made = match style.form {
        Form::Strata => strata(seed),
        Form::Ash => ash(seed),
        Form::Basalt => basalt(seed),
        Form::Snow => snow(seed),
        Form::Ice => ice(seed),
        Form::Loam => loam(seed),
    };
    let base = colour(
        SIZE,
        SIZE,
        style.low,
        &[(style.high, &made.tone), (style.accent, &made.accent)],
    );
    let (low, high) = style.rough;
    let roughness = made
        .gloss
        .map(|g| (low + (high - low) * g).clamp(0.02, 1.0));
    let occlusion = cavity(&made.height, 9.0, 3.2);
    // Some of the occlusion goes into the colour as well. A crack that is only dark in the
    // occlusion map disappears the moment the level puts a light straight down it.
    let base = shade(&base, &occlusion.map(|o| 0.55 + 0.45 * o));
    write_ground_set(
        textures,
        style.name,
        Material {
            colour: base,
            height: made.height,
            relief: style.relief,
            occlusion,
            roughness,
            // Nothing out here is a metal, and a stray fraction of one would make wet rock.
            metallic: Gray::new(SIZE, SIZE),
        },
    )
}

/// Bedded rock. The layers are a sawtooth down the image warped sideways, so each one has a sharp
/// bedding plane at its top and a ramp below it; between them the rock breaks into facets.
fn strata(seed: u64) -> Surface {
    let warp = cloud(seed, 3, 4);
    let bands = 9.0;
    let along = Gray::from_fn(SIZE, SIZE, |x, y| {
        (y as f32 / SIZE as f32 + (warp.at(x, y) - 0.5) * 0.11) * bands
    });
    let step = along.map(|v| v.rem_euclid(1.0));
    let band_tone = along.map(|v| random(seed + 3, v.floor().rem_euclid(bands) as u64, 0));
    // A dark line at the top of each bed, where one layer was laid on the last.
    let bedding = step.map(|v| (1.0 - v * 22.0).clamp(0.0, 1.0));
    // Cells far wider than they are tall, dragged by the same warp as the beds: rock breaks
    // along its bedding, so its facets lie down rather than being scattered like cobbles.
    let raw = cellular(seed + 4, SIZE, SIZE, (9, 26), 1.0);
    let bend = |field: &Gray| {
        Gray::from_fn(SIZE, SIZE, |x, y| {
            field.sample(
                x as f32,
                y as f32 + (warp.at(x, y) - 0.5) * 0.11 * SIZE as f32,
            )
        })
    };
    let (facet_gap, facet_id, facet_near) = (bend(&raw.gap), bend(&raw.id), bend(&raw.near));
    let grit = cloud(seed + 5, 90, 3);
    let stipple = cloud(seed + 7, 300, 2);
    let rubble = cloud(seed + 6, 20, 3);
    let cracks = facet_gap
        .levels(0.05, 0.0)
        .zip(&rubble, |c, n| c * (0.35 + 0.65 * n));
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + step.at(x, y) * 0.09 + facet_near.at(x, y) * 0.05
            - cracks.at(x, y) * 0.3
            - bedding.at(x, y) * 0.1
            + facet_id.at(x, y) * 0.03
            + grit.at(x, y) * 0.03
            + stipple.at(x, y) * 0.012
    });
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (band_tone.at(x, y) * 0.58 + facet_id.at(x, y) * 0.26 + stipple.at(x, y) * 0.16
            - bedding.at(x, y) * 0.4)
            .clamp(0.0, 1.0)
    });
    let accent = cracks.zip(&bedding, |c, b| c.max(b * 0.7));
    let gloss = grit.zip(&cracks, |g, c| (0.35 + g * 0.65) * (1.0 - c * 0.4));
    Surface {
        height,
        tone,
        accent,
        gloss,
    }
}

/// Volcanic sand. Dunes at the large scale, wind ripples at the middle one - a sine whose phase is
/// dragged about by noise, so it bends the way sand does - and pebbles sitting on top.
fn ash(seed: u64) -> Surface {
    let drift = cloud(seed, 6, 5);
    let bend = cloud(seed + 1, 6, 3);
    let ripples = Gray::from_fn(SIZE, SIZE, |x, y| {
        let phase =
            26.0 * std::f32::consts::TAU * y as f32 / SIZE as f32 + (bend.at(x, y) - 0.5) * 22.0;
        0.5 + 0.5 * phase.sin()
    });
    // Two sets of stones. One set all one colour would read as poppy seeds; what makes a scree
    // look like stone is that some of it is lighter than the sand and some is darker.
    let dark = scatter(seed + 2, 120, (3.0, 12.0), true).blur(1.0);
    let pale = scatter(seed + 4, 150, (2.5, 9.0), true).blur(1.0);
    let settled = dark.zip(&pale, |a, b| a.max(b));
    let grit = cloud(seed + 3, 150, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + drift.at(x, y) * 0.1
            + ripples.at(x, y) * 0.022 * (0.4 + 0.6 * drift.at(x, y))
            + settled.at(x, y) * 0.06
            + grit.at(x, y) * 0.02
    });
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.25 + drift.at(x, y) * 0.5 + ripples.at(x, y) * 0.2 + grit.at(x, y) * 0.25
            - dark.at(x, y) * 0.3
            + pale.at(x, y) * 0.55)
            .clamp(0.0, 1.0)
    });
    Surface {
        height,
        tone,
        accent: dark.map(|p| p * 0.55),
        gloss: grit.zip(&settled, |g, p| (0.55 + g * 0.45) * (1.0 - p * 0.5)),
    }
}

/// Cooled lava, which cracks into columns as it shrinks: one cell network for the columns and a
/// finer one over the top of it for what happened afterwards.
fn basalt(seed: u64) -> Surface {
    let columns = cellular(seed, SIZE, SIZE, (7, 7), 0.85);
    let fine = cellular(seed + 1, SIZE, SIZE, (19, 19), 1.0);
    let rubble = cloud(seed + 2, 12, 4);
    let grit = cloud(seed + 3, 110, 3);
    let wide = columns
        .gap
        .levels(0.085, 0.0)
        .zip(&rubble, |c, n| c * (0.55 + 0.45 * n));
    let hairline = fine.gap.levels(0.035, 0.0);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + (1.0 - columns.near.at(x, y)) * 0.05 + columns.id.at(x, y) * 0.04
            - wide.at(x, y) * 0.34
            - hairline.at(x, y) * 0.1
            + grit.at(x, y) * 0.025
    });
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (columns.id.at(x, y) * 0.4 + fine.id.at(x, y) * 0.2 + grit.at(x, y) * 0.4
            - wide.at(x, y) * 0.6)
            .clamp(0.0, 1.0)
    });
    // The accent is the iron-red dust that collects in the cracks, not the cracks themselves.
    let accent = wide.zip(&rubble, |c, n| c * n * 0.8);
    Surface {
        height,
        tone,
        accent,
        gloss: grit.zip(&wide, |g, c| (0.4 + g * 0.6) * (1.0 - c * 0.3)),
    }
}

/// Snow. Drifts, a long wind ripple across them, and a crust in patches: the roughness is what
/// tells the two apart, since the colour of snow is the colour of snow.
fn snow(seed: u64) -> Surface {
    let drift = cloud(seed, 6, 5);
    let bend = cloud(seed + 1, 5, 3);
    let ripples = Gray::from_fn(SIZE, SIZE, |x, y| {
        let phase =
            11.0 * std::f32::consts::TAU * x as f32 / SIZE as f32 + (bend.at(x, y) - 0.5) * 16.0;
        0.5 + 0.5 * phase.sin()
    });
    let crust = cloud(seed + 2, 7, 4).levels(0.5, 0.62);
    let powder = cloud(seed + 3, 140, 2);
    // Sastrugi: the wind does not round a drift off, it cuts a step in the lee of it. One sharp
    // level out of the same drift noise, and the step lands exactly where the drift steepens.
    let scarp = drift.levels(0.54, 0.5);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + drift.at(x, y) * 0.16 - scarp.at(x, y) * 0.05
            + ripples.at(x, y) * 0.05 * (0.55 + 0.45 * drift.at(x, y))
            + powder.at(x, y) * 0.012
            + crust.at(x, y) * 0.01
    });
    // Blue is what a hollow in snow is: the light that got in had to come a long way back out.
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.42 + drift.at(x, y) * 0.45 + ripples.at(x, y) * 0.16 + powder.at(x, y) * 0.1
            - scarp.at(x, y) * 0.18)
            .clamp(0.0, 1.0)
    });
    let accent = Gray::from_fn(SIZE, SIZE, |x, y| {
        ((0.38 - drift.at(x, y)) * 2.6).clamp(0.0, 1.0) * 0.4
    });
    Surface {
        height,
        tone,
        accent,
        gloss: crust.map(|c| 1.0 - c),
    }
}

/// Ice. Two scales of crack, bubbles caught on the way down, and frost in patches: everything
/// here is about what is under the surface rather than on it.
fn ice(seed: u64) -> Surface {
    let sheets = cellular(seed, SIZE, SIZE, (5, 5), 0.9);
    let fine = cellular(seed + 1, SIZE, SIZE, (17, 17), 1.0);
    let deep = cloud(seed + 2, 4, 4);
    let bubbles = scatter(seed + 3, 1100, (1.0, 4.0), true).blur(0.8);
    let frost = cloud(seed + 4, 9, 4).levels(0.52, 0.66);
    let major = sheets.gap.levels(0.03, 0.0);
    let minor = fine.gap.levels(0.018, 0.0).map(|c| c * 0.6);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + deep.at(x, y) * 0.06 - major.at(x, y) * 0.26 - minor.at(x, y) * 0.12
            + bubbles.at(x, y) * 0.02
            + frost.at(x, y) * 0.015
    });
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.25 + deep.at(x, y) * 0.45 + sheets.id.at(x, y) * 0.2 + frost.at(x, y) * 0.3
            - major.at(x, y) * 0.5)
            .clamp(0.0, 1.0)
    });
    // White: the bubbles and the crazed ice around a crack, which is where it scatters.
    let accent = Gray::from_fn(SIZE, SIZE, |x, y| {
        (bubbles.at(x, y) * 0.9 + minor.at(x, y) * 0.35 + frost.at(x, y) * 0.3).clamp(0.0, 1.0)
    });
    Surface {
        height,
        tone,
        accent,
        gloss: Gray::from_fn(SIZE, SIZE, |x, y| {
            (frost.at(x, y) * 0.8 + major.at(x, y) * 0.5 + bubbles.at(x, y) * 0.3).clamp(0.0, 1.0)
        }),
    }
}

/// Loam. Clumps of earth, roots running through it, and the litter that has fallen on it.
fn loam(seed: u64) -> Surface {
    let clumps = cellular(seed, SIZE, SIZE, (14, 14), 1.0);
    let damp = cloud(seed + 1, 5, 4);
    let grit = cloud(seed + 2, 120, 3);
    // Roots: folded noise sampled through a warp, which branches the filaments the way a root
    // does rather than leaving them as parallel worms.
    let source = cloud(seed + 3, 7, 4);
    let (wx, wy) = (cloud(seed + 4, 4, 3), cloud(seed + 5, 4, 3));
    let roots = Gray::from_fn(SIZE, SIZE, |x, y| {
        let sx = x as f32 + (wx.at(x, y) - 0.5) * 90.0;
        let sy = y as f32 + (wy.at(x, y) - 0.5) * 90.0;
        1.0 - (2.0 * source.sample(sx, sy) - 1.0).abs()
    })
    .levels(0.9, 0.985);
    let litter = scatter(seed + 6, 240, (5.0, 14.0), true);
    // Earth is lumps, not tiles: the distance to the nearest cell centre domes each clod, and
    // the cell's own tone is left almost out of it, or the ground reads as stained glass.
    let lumps = clumps.near.map(|d| (1.0 - d).clamp(0.0, 1.0));
    let between = clumps.gap.levels(0.07, 0.0);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + damp.at(x, y) * 0.07 + lumps.at(x, y) * 0.1 - between.at(x, y) * 0.04
            + roots.at(x, y) * 0.07
            + litter.at(x, y) * 0.06
            + grit.at(x, y) * 0.035
    });
    let tone = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.12 + lumps.at(x, y) * 0.32 + grit.at(x, y) * 0.34 + (1.0 - damp.at(x, y)) * 0.3
            - between.at(x, y) * 0.1
            + roots.at(x, y) * 0.2)
            .clamp(0.0, 1.0)
    });
    Surface {
        height,
        tone,
        accent: litter.zip(&roots, |l, r| (l * 0.7 + r * 0.25).clamp(0.0, 1.0)),
        gloss: Gray::from_fn(SIZE, SIZE, |x, y| {
            (0.4 + grit.at(x, y) * 0.6 - damp.at(x, y) * 0.35).clamp(0.0, 1.0)
        }),
    }
}

// ----- Specials ----------------------------------------------------------------------------------

/// Lava: a crust of cooled plates that have drifted apart, and what is still underneath them.
///
/// The emissive map is the cracks alone, already orange, so a level can hang a light on it
/// without having to choose a colour twice.
fn make_lava(textures: &Path) -> usize {
    let seed = 410;
    let plates = cellular(seed, SIZE, SIZE, (6, 6), 0.9);
    let fine = cellular(seed + 1, SIZE, SIZE, (16, 16), 1.0);
    let flow = cloud(seed + 2, 5, 4);
    let grit = cloud(seed + 3, 120, 3);
    // Wide where the plates have pulled furthest apart, and only there. What is still lit is a
    // matter of where the flow beneath happens to run, so whole stretches of crack are cold.
    let heat = flow.map(|f| (f * 1.7 - 0.45).clamp(0.0, 1.0));
    let split = plates
        .gap
        .levels(0.1, 0.0)
        .zip(&heat, |c, f| c * (0.12 + 0.88 * f));
    let hairline = fine.gap.levels(0.03, 0.0).zip(&heat, |c, f| c * f * 0.7);
    let crack = split.zip(&hairline, |a, b| a.max(b));
    // The core of a crack is hotter than its lip, so the glow has an edge and a middle.
    let core = split.map(|c| ((c - 0.45) * 2.4).clamp(0.0, 1.0));
    // The crust is cut by every crack, lit or not, so the cold ones still read as cracks.
    let all = plates
        .gap
        .levels(0.1, 0.0)
        .zip(&fine.gap.levels(0.03, 0.0), |a, b| a.max(b * 0.7));
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.5 + (1.0 - plates.near.at(x, y)) * 0.06 + plates.id.at(x, y) * 0.03 - all.at(x, y) * 0.38
            + grit.at(x, y) * 0.03
    });
    let base = colour(
        SIZE,
        SIZE,
        [0.009, 0.0085, 0.008],
        &[
            ([0.03, 0.028, 0.026], &grit),
            ([0.018, 0.016, 0.015], &plates.id.map(|i| i * 0.5)),
            ([0.004, 0.004, 0.004], &all),
            ([0.55, 0.14, 0.01], &crack),
            ([1.0, 0.62, 0.12], &core),
        ],
    );
    let roughness = Gray::from_fn(SIZE, SIZE, |x, y| {
        (0.9 - all.at(x, y) * 0.35 - grit.at(x, y) * 0.1).clamp(0.2, 1.0)
    });
    let files = write_set(
        textures,
        "lava",
        Material {
            colour: base,
            height,
            relief: 9.0,
            // The cracks are lit from inside, so they must not be darkened by occlusion too.
            occlusion: cavity(&plates.near, 9.0, 2.0),
            roughness,
            metallic: Gray::new(SIZE, SIZE),
        },
    );
    let glow = crack.blur(1.2);
    let emissive = colour(
        SIZE,
        SIZE,
        [0.0, 0.0, 0.0],
        &[
            ([0.85, 0.2, 0.01], &glow),
            ([1.0, 0.75, 0.25], &core.blur(0.8)),
        ],
    );
    save_rgb(&emissive, &textures.join("lava_emissive.png"));
    files + 1
}

/// Industrial floor grating: bars over a void, with a solid kick edge where one panel of it ends
/// and the next begins - which is every metre, so a walkway can be cut anywhere sensible.
fn make_grate(textures: &Path) -> usize {
    let mut bars = Canvas::metres(SIZE, TILE_METRES);
    let mut edge = Canvas::metres(SIZE, TILE_METRES);
    // The load-bearing bars run one way close together; the ties across them are thinner.
    for k in 0..20 {
        let x = k as f32 * 0.1;
        bars.rect(x + 0.012, 0.0, x + 0.052, 2.0, 1.0);
    }
    for k in 0..8 {
        let y = k as f32 * 0.25;
        bars.rect(0.0, y + 0.008, 2.0, y + 0.032, 0.85);
    }
    for at in [0.0, 1.0, 2.0] {
        edge.rect(at - 0.03, 0.0, at + 0.03, 2.0, 1.0);
        edge.rect(0.0, at - 0.03, 2.0, at + 0.03, 1.0);
    }
    let (bars, edge) = (bars.done(), edge.done());
    let solid = bars.zip(&edge, |b, e| b.max(e));
    let worn = cloud(510, 8, 5).levels(0.42, 0.62);
    let grime = streaked(511, 30, 3, (1, 10));
    let grain = cloud(512, 110, 2);
    let height = Gray::from_fn(SIZE, SIZE, |x, y| {
        0.12 + solid.at(x, y) * 0.8 + edge.at(x, y) * 0.06 + grain.at(x, y) * 0.02 * solid.at(x, y)
    });
    // The top of a bar is polished by boots; the sides of it are not.
    let tread = solid
        .blur(1.5)
        .zip(&solid, |wide, s| (s - wide * 0.55).max(0.0) * 2.0);
    let base = colour(
        SIZE,
        SIZE,
        [0.003, 0.003, 0.003],
        &[
            ([0.055, 0.055, 0.058], &solid),
            ([0.33, 0.33, 0.335], &tread.zip(&worn, |t, w| t * w)),
            (
                [0.17, 0.08, 0.035],
                &solid.zip(&grime, |s, g| s * g * g * 0.6),
            ),
        ],
    );
    let roughness = Gray::from_fn(SIZE, SIZE, |x, y| {
        let s = solid.at(x, y);
        (1.0 - s * 0.42 - tread.at(x, y) * worn.at(x, y) * 0.2 + grain.at(x, y) * 0.08 * s)
            .clamp(0.1, 1.0)
    });
    write_set(
        textures,
        "grate",
        Material {
            colour: base,
            height,
            relief: 7.0,
            // Nothing lights the void, so it is as occluded as the format can say.
            occlusion: solid
                .blur(2.5)
                .zip(&solid, |wide, s| (0.1 + s * 0.9) * (1.0 - wide * 0.2)),
            roughness,
            metallic: solid.map(|s| s * 0.9),
        },
    )
}

// ----- The kit sheet -----------------------------------------------------------------------------

/// The sheet a dozen models share, in strips that run its whole width. The layout is
/// [`crate::kit_sheet`]'s, so the models' UVs and this drawing cannot drift apart.
fn make_kit(textures: &Path) -> usize {
    let size = KIT_SIZE as usize;
    let per_metre = size as f32 / KIT_METRES;
    let band = |name: &str| {
        let (top, bottom) = strip_rows(name);
        Gray::from_fn(size, size, |_, y| {
            if y >= top as usize && y < bottom as usize {
                1.0
            } else {
                0.0
            }
        })
    };
    let masks: Vec<(&str, Gray)> = KIT_STRIPS
        .iter()
        .map(|(name, _)| (*name, band(name)))
        .collect();
    let mask = |name: &str| {
        &masks
            .iter()
            .find(|(strip, _)| *strip == name)
            .expect("the kit sheet should have that strip")
            .1
    };
    // Bound once each: the search above is by name, and a closure that ran it per pixel would
    // turn every expression below into a string comparison a million times over.
    let (panel, dark, hazard, vent) = (mask("panel"), mask("dark"), mask("hazard"), mask("vent"));
    let (edge, rubber, light) = (mask("edge"), mask("rubber"), mask("light"));
    let (display, white) = (mask("screen"), mask("white"));
    let grain = cloud(51, 8, 5);
    let fine = cloud(52, 128, 2);
    let brushed = streaked(53, 96, 3, (24, 1));

    // What is raised off each strip and what is cut into it.
    let (mut up, mut down) = (Canvas::pixels(size, size), Canvas::pixels(size, size));
    let (top, bottom) = strip_rows("panel");
    for k in 0..4 {
        let x = (k * size / 4) as f32;
        down.line(x, top as f32, x, bottom as f32, 4.0, 1.0);
        for y in [top + 16, bottom - 16] {
            for dx in [20.0, (size / 4) as f32 - 20.0] {
                up.disc(x + dx, y as f32, 6.0, 1.0);
            }
        }
    }
    let (top, _) = strip_rows("vent");
    for k in 0..5 {
        let y = (top + 14 + k * 22) as f32;
        down.rounded(24.0, y, size as f32 - 24.0, y + 11.0, 5.0, 1.0);
    }
    let (top, bottom) = strip_rows("dark");
    for k in 0..16 {
        let x = (32 + k * 64) as f32;
        up.disc(x, (top + 27) as f32, 7.0, 1.0);
        up.disc(x, (bottom - 27) as f32, 7.0, 1.0);
    }
    let (top, bottom) = strip_rows("rubber");
    for k in 0..64 {
        let x = (k * 16) as f32;
        down.line(x, (top + 6) as f32, x + 8.0, (bottom - 6) as f32, 3.0, 1.0);
    }
    let (raised, cut) = (up.softened(1.5), down.softened(1.2));

    // The hazard stripes: a diagonal every 25 centimetres, wrapping across the sheet's width.
    let (top, bottom) = strip_rows("hazard");
    let mut diagonals = Canvas::pixels(size, size);
    let period = (0.25 * per_metre).round();
    let tall = (bottom - top) as f32;
    for k in 0..(size as f32 / period).ceil() as usize {
        let x = k as f32 * period;
        diagonals.polygon(
            &[
                (x, bottom as f32),
                (x + period * 0.5, bottom as f32),
                (x + period * 0.5 + tall, top as f32),
                (x + tall, top as f32),
            ],
            1.0,
        );
    }
    let stripes = diagonals.done().zip(hazard, |s, m| s * m);

    let screen = kit_screen(size);
    let glow = screen.zip(light, |s, l| s.max(l));

    // Wear: bright metal through paint, wherever the height changes and along every strip's edges.
    let relief = raised.zip(&cut, |a, b| a.max(b)).blur(4.0);
    let patches = grain.levels(0.4, 0.6);
    let wear = Gray::from_fn(size, size, |x, y| relief.at(x, y) * 2.5 * patches.at(x, y))
        .levels(0.3, 0.55);
    let wear = Gray::from_fn(size, size, |x, y| {
        wear.at(x, y) * (1.0 - rubber.at(x, y)) * (1.0 - light.at(x, y)) * (1.0 - display.at(x, y))
    });
    let painted = Gray::from_fn(size, size, |x, y| {
        panel.at(x, y) + hazard.at(x, y) + vent.at(x, y) + white.at(x, y)
    });
    let engraved = cut.zip(display, |c, s| c * (1.0 - s));

    let base = colour(
        size,
        size,
        [0.42, 0.44, 0.47],
        &[
            ([0.075, 0.078, 0.085], dark),
            ([0.85, 0.55, 0.03], hazard),
            ([0.02, 0.02, 0.02], &stripes),
            ([0.3, 0.31, 0.33], vent),
            ([0.62, 0.63, 0.65], edge),
            ([0.025, 0.025, 0.028], rubber),
            ([0.9, 0.9, 0.9], light),
            ([0.01, 0.02, 0.025], display),
            ([0.35, 0.8, 1.0], &screen),
            ([0.85, 0.85, 0.85], white),
            ([0.6, 0.6, 0.58], &wear),
            ([0.01, 0.01, 0.012], &engraved),
        ],
    );
    let dirt = Gray::from_fn(size, size, |x, y| {
        1.0 - (grain.at(x, y) * 0.35 + fine.at(x, y) * 0.1)
            * (1.0 - light.at(x, y))
            * (1.0 - display.at(x, y))
    });
    let base = shade(&base, &dirt);
    let bare = Gray::from_fn(size, size, |x, y| dark.at(x, y) + edge.at(x, y));
    let height = Gray::from_fn(size, size, |x, y| {
        0.5 + raised.at(x, y) * 0.22 - cut.at(x, y) * 0.4
            + fine.at(x, y) * 0.012
            + brushed.at(x, y) * 0.03 * bare.at(x, y)
    });
    let roughness = Gray::from_fn(size, size, |x, y| {
        (0.58 * painted.at(x, y)
            + 0.38 * dark.at(x, y)
            + 0.3 * edge.at(x, y)
            + 0.9 * rubber.at(x, y)
            + 0.35 * light.at(x, y)
            + 0.12 * display.at(x, y)
            + grain.at(x, y) * 0.18
            + brushed.at(x, y) * 0.12 * bare.at(x, y)
            - wear.at(x, y) * 0.2)
            .clamp(0.05, 1.0)
    });
    let metallic = Gray::from_fn(size, size, |x, y| {
        (0.12 * painted.at(x, y)
            + 0.85 * dark.at(x, y)
            + 0.95 * edge.at(x, y)
            + wear.at(x, y) * 0.8)
            .min(1.0)
    });
    let files = write_set(
        textures,
        "kit",
        Material {
            colour: base,
            height,
            relief: 5.0,
            occlusion: cut.blur(2.5).map(|c| 1.0 - c * 0.6),
            roughness,
            metallic,
        },
    );
    save_rgb(
        &colour(size, size, [0.0, 0.0, 0.0], &[([1.0, 1.0, 1.0], &glow)]),
        &textures.join("kit_emissive.png"),
    );
    files + 1
}

/// The console strip: four readouts, drawn once and read both as colour and as what glows.
fn kit_screen(size: usize) -> Gray {
    let (top, bottom) = strip_rows("screen");
    let (top, bottom) = (top as f32, bottom as f32);
    let mut panel = Canvas::pixels(size, size);
    let titles = [
        "HALCYON DRIFT",
        "DOOR CONTROL",
        "SECTOR STATUS",
        "REACTOR LINK",
    ];
    // The boxes and the readout first, drawn supersampled; the lettering afterwards, straight on
    // to the finished mask, since a glyph is already anti-aliased and shrinking it twice is how
    // seventeen-pixel text turns to soup.
    for column in 0..titles.len() {
        let x = (20 + column * 256) as f32;
        panel.frame(x - 8.0, top + 10.0, x + 232.0, bottom - 10.0, 2.0, 0.59);
        for line in 0..4u64 {
            let y = top + 46.0 + line as f32 * 22.0;
            let lit = random(54, column as u64, line) < 0.5;
            panel.rect(x, y + 4.0, x + 8.0, y + 12.0, if lit { 1.0 } else { 0.35 });
            let length = 60.0 + random(54, column as u64, 100 + line) * 140.0;
            panel.line(x + 16.0, y + 8.0, x + 16.0 + length, y + 8.0, 5.0, 0.67);
        }
        let trace: Vec<(f32, f32)> = (0..19u64)
            .map(|k| {
                (
                    x + 4.0 + k as f32 * 12.0,
                    bottom - 22.0 - random(54, column as u64, 200 + k) * 18.0,
                )
            })
            .collect();
        panel.polyline(&trace, 2.0, 1.0);
    }
    let mut screen = panel.done();
    for (column, title) in titles.iter().enumerate() {
        let x = (20 + column * 256) as f32;
        text(&mut screen, title, (x, top + 24.0), 17.0, Anchor::Left, 1.0);
    }
    // Scanlines: every third row of the strip is dimmer, which is what says this is a display and
    // not a sticker.
    for y in (top as usize..bottom as usize).step_by(3) {
        for x in 0..size {
            screen.pixels[y * size + x] *= 170.0 / 255.0;
        }
    }
    screen
}

// ----- Signs -------------------------------------------------------------------------------------

/// A backlit sign plate, 1024x256: a number in a box, a title, a rule, a subtitle, slightly worn.
///
/// One image serves as the colour and as the emissive map, since what glows is the lettering; the
/// level lights each in its sector's colour. A plate and not a decal, because the engine draws
/// decals from 256-pixel squares and lettering wants better.
pub fn write_sign(assets: &Path, stem: &str, number: &str, title: &str, subtitle: &str) {
    let (width, height) = (1024usize, 256usize);
    let mut ink = Canvas::pixels(width, height);
    ink.frame(
        3.0,
        3.0,
        width as f32 - 4.0,
        height as f32 - 4.0,
        5.0,
        0.275,
    );
    ink.frame(22.0, 22.0, 234.0, 234.0, 10.0, 1.0);
    ink.rect(270.0, 150.0, 1000.0, 160.0, 1.0);
    let mut plate = ink.done();
    text(
        &mut plate,
        number,
        (128.0, 124.0),
        150.0,
        Anchor::Centre,
        1.0,
    );
    text(&mut plate, title, (270.0, 92.0), 74.0, Anchor::Left, 1.0);
    text(
        &mut plate,
        subtitle,
        (270.0, 200.0),
        34.0,
        Anchor::Left,
        0.667,
    );

    // A seed from the name, so two signs are worn differently and each is worn the same way twice.
    let seed = stem.bytes().fold(0x51_77u64, |acc, b| {
        acc.wrapping_mul(131).wrapping_add(b as u64)
    });
    let gone = clouds(seed, width, height, 12, 4, (1, 4)).levels(0.3, 0.5);
    let plate = Gray::from_fn(width, height, |x, y| {
        // The plate is not black: an unlit sign still catches the corridor's light.
        plate.at(x, y).max(0.04) * (0.55 + 0.45 * gone.at(x, y))
    });
    let mut out = ::image::RgbImage::new(width as u32, height as u32);
    for (index, pixel) in out.pixels_mut().enumerate() {
        // Already a display-referred image, so the values go out as they are.
        let value = byte(plate.at(index % width, index / width));
        *pixel = Rgb([value, value, value]);
    }
    save_rgb(&out, &assets.join("textures").join(format!("{stem}.png")));
}

// ----- Decals ------------------------------------------------------------------------------------

/// Paint that has been walked on and scrubbed at: an alpha with patches gone from it.
fn worn(alpha: &Gray, seed: u64) -> Gray {
    let gone = clouds(seed, alpha.width, alpha.height, 10, 5, (1, 1)).levels(0.35, 0.6);
    alpha.zip(&gone, |a, g| a * (0.25 + 0.75 * g))
}

/// A radial falloff that is certainly zero at the border, which is what a decal needs and what a
/// blurred disc cannot promise.
fn falloff(size: usize, inner: f32, outer: f32) -> Gray {
    let half = size as f32 * 0.5;
    Gray::from_fn(size, size, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
        let d = (dx * dx + dy * dy).sqrt() / half;
        let t = ((outer - d) / (outer - inner)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    })
}

fn make_decals(decals: &Path) -> usize {
    // Chevrons across a threshold, yellow on bare deck. Eight to the width, so a run of them
    // laid end to end does not show where one decal stopped.
    let (width, height) = (1024usize, 256usize);
    let mut arrows = Canvas::pixels(width, height);
    let (period, bar, apex) = (128.0, 64.0, 128.0);
    for k in 0..8 {
        let x = k as f32 * period;
        arrows.polygon(
            &[
                (x, 0.0),
                (x + bar, 0.0),
                (x + bar + apex, apex),
                (x + apex, apex),
            ],
            1.0,
        );
        arrows.polygon(
            &[
                (x + apex, apex),
                (x + bar + apex, apex),
                (x + bar, height as f32),
                (x, height as f32),
            ],
            1.0,
        );
    }
    let alpha = worn(&arrows.done(), 70);
    let mut chevrons = RgbaImage::new(width as u32, height as u32);
    for (index, pixel) in chevrons.pixels_mut().enumerate() {
        // Hazard yellow, as painted rather than as lit.
        *pixel = Rgba([230, 160, 10, byte(alpha.at(index % width, index / width))]);
    }
    save_rgba(&chevrons, &decals.join("chevrons.png"));

    // A stain: something leaked here once. Dark, soft-edged, and mostly a change of roughness.
    let size = 512usize;
    let blotch = clouds(71, size, size, 4, 5, (1, 1)).levels(0.4, 0.62);
    let alpha = falloff(size, 0.25, 0.95).zip(&blotch, |f, b| f * b);
    let mut stain = RgbaImage::new(size as u32, size as u32);
    for (index, pixel) in stain.pixels_mut().enumerate() {
        *pixel = Rgba([12, 12, 12, byte(alpha.at(index % size, index / size))]);
    }
    save_rgba(&stain, &decals.join("stain.png"));

    // A blast mark: black where it burnt, ragged and grey-brown where the heat ran out.
    //
    // The edge is a radius that varies with the angle rather than an alpha that fades, so the
    // mark has arms and bites out of it instead of being a smudge. The noise that varies it is
    // read in polar coordinates - angle across, radius down - and it is a tiling noise, so the
    // arms meet themselves where the angle comes round to nothing.
    let size = 512usize;
    let ragged = clouds(72, size, size, 6, 4, (1, 1));
    let arms = clouds(73, size, size, 14, 4, (1, 9));
    let half = size as f32 * 0.5;
    let mark = Gray::from_fn(size, size, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
        let radius = (dx * dx + dy * dy).sqrt() / half;
        let angle = dy.atan2(dx) / std::f32::consts::TAU + 0.5;
        let spoke = arms.sample(angle * size as f32, radius * size as f32);
        let edge = (0.58 + (ragged.at(x, y) - 0.5) * 0.22 + (spoke - 0.5) * 0.26).min(0.93);
        let burnt = ((edge - radius) / 0.16 + 0.2).clamp(0.0, 1.0);
        // Soot carries further than the burn, and thins to nothing before the border.
        let haze = ((0.92 - radius) / 0.5).clamp(0.0, 1.0) * (0.15 + 0.3 * ragged.at(x, y));
        (burnt + haze * (1.0 - burnt)).clamp(0.0, 1.0)
    });
    let core = mark.map(|m| ((m - 0.55) * 2.4).clamp(0.0, 1.0));
    let mut scorch = RgbaImage::new(size as u32, size as u32);
    for (index, pixel) in scorch.pixels_mut().enumerate() {
        let (x, y) = (index % size, index / size);
        let ash = 1.0 - core.at(x, y);
        // Soot in the middle, a rim of grey ash outside it.
        let tint = [0.012 + ash * 0.05, 0.011 + ash * 0.042, 0.010 + ash * 0.036];
        *pixel = Rgba([
            srgb_byte(tint[0]),
            srgb_byte(tint[1]),
            srgb_byte(tint[2]),
            byte((mark.at(x, y) * 1.6).min(1.0)),
        ]);
    }
    save_rgba(&scorch, &decals.join("scorch.png"));
    3
}

// ----- The sky -----------------------------------------------------------------------------------

/// An equirectangular starfield, in floats so the brightest stars can be brighter than white.
///
/// The stars are placed on the sphere and not on the image: a latitude band near a pole is a
/// sliver of solid angle and a full row of pixels, so anything scattered evenly over the picture
/// piles up into a crown there. Sampling `sin(declination)` uniformly instead puts them where
/// they belong, and the blob each is drawn as is widened in longitude by the same amount the
/// projection squeezes it, so a star near the pole is still round when the sphere is looked at.
fn make_sky(textures: &Path) -> usize {
    // Radiance files barely compress, so the sky is as big as its stars need and no bigger.
    let (width, height) = (2048usize, 1024usize);
    let seed = 610;
    let mut sky = vec![[0.0f32; 3]; width * height];

    // A faint band with something going on in it: a wobble about the equator so that it is not a
    // stripe, and noise along it so that it is not smooth. Both are periodic in longitude, so
    // there is nothing to see where the map wraps.
    let veil = clouds(seed + 1, width, height, 6, 5, (1, 3));
    let knots = clouds(seed + 2, width, height, 14, 4, (1, 2));
    for y in 0..height {
        let v = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let turn = u * std::f32::consts::TAU;
            let centre = 0.5 + 0.085 * turn.sin() + 0.035 * (2.0 * turn).cos();
            let across = (v - centre) / 0.115;
            let band = (-across * across).exp();
            let cloud_at = veil.at(x, y);
            let density = band * cloud_at * cloud_at * 0.09;
            let hot = band * knots.at(x, y).powi(6) * 0.05;
            let pixel = &mut sky[y * width + x];
            pixel[0] += density * 0.55 + hot * 0.9;
            pixel[1] += density * 0.5 + hot * 0.7;
            pixel[2] += density * 0.95 + hot * 1.0;
        }
    }

    let stars = 2600u64;
    for star in 0..stars {
        // Uniform on the sphere: longitude is flat, and the sine of the declination is too.
        let longitude = random(seed, star, 0);
        let sine = random(seed, star, 1) * 2.0 - 1.0;
        let declination = sine.asin();
        let v = 0.5 - declination / std::f32::consts::PI;
        let cx = longitude * width as f32;
        let cy = v * height as f32;
        // Many faint, few bright: a power law, which is roughly what a magnitude scale is.
        let roll = random(seed, star, 2).max(1.0 / 4096.0);
        let brightness = 0.03 * roll.powf(-0.8);
        // Cool blue-white to warm orange, with most stars near the middle.
        let heat = (random(seed, star, 3) + random(seed, star, 4)) * 0.5;
        let tint = [
            0.72 + heat * 0.42,
            0.82 + (0.5 - (heat - 0.5).abs()) * 0.24,
            1.08 - heat * 0.45,
        ];
        // Round on the sphere means wide in the image wherever the projection is squeezed.
        let stretch = (1.0 / declination.cos().max(0.02)).min(24.0);
        let sigma = 0.5 + brightness.min(4.0) * 0.14;
        let reach = (sigma * 2.5).ceil();
        let span_x = (reach * stretch).ceil() as isize;
        for dy in -(reach as isize)..=reach as isize {
            let y = cy.floor() as isize + dy;
            if y < 0 || y >= height as isize {
                continue;
            }
            for dx in -span_x..=span_x {
                let x = cx.floor() as isize + dx;
                let fx = (x as f32 + 0.5 - cx) / stretch;
                let fy = y as f32 + 0.5 - cy;
                let d2 = (fx * fx + fy * fy) / (sigma * sigma);
                if d2 > 9.0 {
                    continue;
                }
                let fall = (-0.5 * d2).exp() * brightness;
                let pixel = &mut sky[y as usize * width + x.rem_euclid(width as isize) as usize];
                for (channel, &k) in pixel.iter_mut().zip(&tint) {
                    *channel += fall * k;
                }
            }
        }
    }

    // And the one star that is near: the sun of whatever system this is, where the level that
    // has its light coming in through a breach says it is.
    let to_star = towards_sun(STAR[0], STAR[1]);
    for y in 0..height {
        let elevation = (0.5 - (y as f32 + 0.5) / height as f32) * std::f32::consts::PI;
        for x in 0..width {
            let azimuth = ((x as f32 + 0.5) / width as f32 - 0.5) * std::f32::consts::TAU;
            let direction = [
                azimuth.sin() * elevation.cos(),
                elevation.sin(),
                -azimuth.cos() * elevation.cos(),
            ];
            let cosine: f32 = direction.iter().zip(to_star).map(|(a, b)| a * b).sum();
            let angle = cosine.clamp(-1.0, 1.0).acos().to_degrees();
            if angle > 30.0 {
                continue;
            }
            let shine = (1.0 - smooth(0.7, 1.0, angle)) * 80.0 + (-angle / 2.2).exp() * 1.5;
            let pixel = &mut sky[y * width + x];
            for (channel, tint) in pixel.iter_mut().zip([1.0, 0.95, 0.88]) {
                *channel += shine * tint;
            }
        }
    }

    let pixels: Vec<Rgb<f32>> = sky.into_iter().map(Rgb).collect();
    save_hdr(&pixels, width, height, &textures.join("sky_stars.hdr"));
    1
}

// ----- Skies over ground -------------------------------------------------------------------------

/// Where the near star is in `sky_stars.hdr`, as the rotation of the light that is its light:
/// low in the east, which is the side Meridian's hangar is open on.
pub const STAR: [f32; 3] = [-22.0, 90.0, 0.0];

/// What a planet's sky looks like from its surface.
pub struct Sky {
    /// Straight up, at the horizon, and what the panorama shows below the horizon (which lights
    /// the underside of things, and is what a gap in the mountains shows).
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    /// The sun's light as the scene has it: its rotation in degrees (pitch, yaw), and the disc's
    /// colour. No disc for a sky that is overcast.
    pub sun: Option<([f32; 2], [f32; 3])>,
    /// How much cloud or blown dust is in it, 0 to 1, and what colour that is.
    pub cloud: f32,
    pub cloud_colour: [f32; 3],
    pub seed: u64,
}

/// Where a directional light with this pitch and yaw (degrees, the scene's `rotation`) shines
/// from: yaw about Y after pitch about X, applied to the -Z a light looks along, and turned round.
fn towards_sun(pitch: f32, yaw: f32) -> [f32; 3] {
    let (pitch, yaw) = (pitch.to_radians(), yaw.to_radians());
    let forward = [
        -pitch.cos() * yaw.sin(),
        pitch.sin(),
        -pitch.cos() * yaw.cos(),
    ];
    forward.map(|v| -v)
}

/// A sky as an equirectangular panorama, `textures/<stem>.hdr`.
///
/// A painted sky and not the engine's atmosphere, for two reasons. A planet that is not Earth
/// does not have Earth's air, and these are a dust sky and a blizzard. And the atmosphere's
/// aerial perspective fills with sunlight inside anything the sun's shadow maps put in shade -
/// a bunker's floor comes out in lit and unlit squares - so a level with a roof in it cannot
/// have one.
pub fn write_sky(assets: &Path, stem: &str, sky: &Sky) {
    let (width, height) = (1024usize, 512usize);
    let veil = clouds(sky.seed, width, height, 5, 5, (2, 4));
    let wisps = clouds(sky.seed + 1, width, height, 11, 4, (2, 3));
    let sun = sky
        .sun
        .map(|(rotation, colour)| (towards_sun(rotation[0], rotation[1]), colour));
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let elevation = (0.5 - (y as f32 + 0.5) / height as f32) * std::f32::consts::PI;
        for x in 0..width {
            let azimuth = ((x as f32 + 0.5) / width as f32 - 0.5) * std::f32::consts::TAU;
            let direction = [
                azimuth.sin() * elevation.cos(),
                elevation.sin(),
                -azimuth.cos() * elevation.cos(),
            ];
            let up = direction[1];
            // The horizon's colour reaches a long way up a dusty sky and gives way fast in a
            // clear one: the square root is somewhere between.
            let climb = up.max(0.0).sqrt();
            let mut colour: [f32; 3] =
                std::array::from_fn(|i| sky.horizon[i] + (sky.zenith[i] - sky.horizon[i]) * climb);
            // Cloud is thickest seen edge on, which is near the horizon.
            let cover = (veil.at(x, y) * 0.7 + wisps.at(x, y) * 0.3 - (1.0 - sky.cloud)).max(0.0)
                / sky.cloud.max(1e-3);
            let cover = (cover * (1.2 - 0.6 * climb)).clamp(0.0, 1.0);
            for (channel, cloud) in colour.iter_mut().zip(sky.cloud_colour) {
                *channel += (cloud - *channel) * cover * sky.cloud;
            }
            if let Some((to_sun, tint)) = sun {
                let cosine: f32 = direction.iter().zip(to_sun).map(|(a, b)| a * b).sum();
                let angle = cosine.clamp(-1.0, 1.0).acos().to_degrees();
                // The disc, the glare round it, and the glow that fills that side of the sky.
                let disc = 1.0 - smooth(0.9, 1.3, angle);
                let glare = (-angle / 4.5).exp();
                let glow = (-angle / 28.0).exp();
                let shine = (disc * 60.0 + glare * 3.0 + glow * 0.55) * (1.0 - cover * 0.8);
                for (channel, tint) in colour.iter_mut().zip(tint) {
                    *channel += tint * shine;
                }
            }
            if up < 0.0 {
                let sink = smooth(0.0, -0.06, up);
                for (channel, ground) in colour.iter_mut().zip(sky.ground) {
                    *channel += (ground - *channel) * sink;
                }
            }
            pixels.push(Rgb(colour));
        }
    }
    let path = assets.join(format!("textures/{stem}.hdr"));
    save_hdr(&pixels, width, height, &path);
}

fn smooth(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
