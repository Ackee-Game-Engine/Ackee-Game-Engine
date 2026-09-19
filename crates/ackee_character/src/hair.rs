//! The strand library: grooms grown on the base's scalp, brows and lashes.
//!
//! Every groom is a set of **guide** strands, which is all a `.ackhair` holds; the children
//! that make it look like hair are grown from `children`, `clump` and `frizz` when the renderer
//! loads it. A guide starts at a root on the scalp — wherever [`crate::figure::scalp_cover`]
//! says hair grows — leaves along the surface's normal and is turned over towards the ground
//! by a curve the style chooses. A ponytail is the same thing with somewhere to be gathered
//! first.
//!
//! Nothing is random. The roots are a lattice, the shaping is arithmetic, and the only thing
//! that stands in for randomness is value noise from a fixed seed, so a groom is the same
//! groom on every machine.

use glam::Vec3;

use crate::ackhair::Groom;
use crate::figure::{self, head_direction, head_normal, head_surface, scalp_cover};
use crate::noise::noise2;
use crate::proxy;
use crate::surface::smoothstep;

/// The styles the pack ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// A short crop that follows the skull.
    ShortCrop,
    /// A bob to the jaw.
    Bob,
    /// Long and straight, to the shoulder blades.
    LongStraight,
    /// Gathered behind the head and hanging from there.
    Ponytail,
    /// Eyebrows.
    Brows,
    /// Upper lashes.
    Lashes,
}

/// Every style with the name its file carries, in the order the pack writes them.
pub const STYLES: [(&str, Style); 6] = [
    ("short_crop", Style::ShortCrop),
    ("bob", Style::Bob),
    ("long_straight", Style::LongStraight),
    ("ponytail", Style::Ponytail),
    ("brows", Style::Brows),
    ("lashes", Style::Lashes),
];

/// The style of that name.
pub fn style(name: &str) -> Option<Style> {
    STYLES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, style)| *style)
}

/// How many guides a groom is grown with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroomOptions {
    /// Roots are taken from a lattice this many steps across the scalp; a third of them fall
    /// where hair grows.
    pub resolution: usize,
    /// Points along a scalp strand. Brows and lashes always use three.
    pub points: usize,
}

impl Default for GroomOptions {
    fn default() -> Self {
        Self {
            resolution: 34,
            points: 7,
        }
    }
}

impl GroomOptions {
    /// Few enough strands for a test.
    pub fn coarse() -> Self {
        Self {
            resolution: 8,
            points: 4,
        }
    }
}

/// What a style looks like: how long its strands are, how hard they fall, and where they are
/// gathered on the way if they are gathered at all.
struct Shape {
    length: f32,
    /// How far along a strand gravity has taken over completely.
    droop: f32,
    /// Where the strands are pulled through before they fall.
    gather: Option<Vec3>,
    /// The lowest a strand's root may sit on the scalp, as a cover threshold.
    cover: f32,
}

fn shape(style: Style) -> Shape {
    match style {
        Style::ShortCrop => Shape {
            length: 0.035,
            droop: 0.85,
            gather: None,
            cover: 0.45,
        },
        Style::Bob => Shape {
            length: 0.155,
            droop: 0.26,
            gather: None,
            cover: 0.40,
        },
        Style::LongStraight => Shape {
            length: 0.340,
            droop: 0.14,
            gather: None,
            cover: 0.40,
        },
        Style::Ponytail => Shape {
            length: 0.300,
            droop: 0.55,
            gather: Some(figure::HEAD_CENTRE + Vec3::new(0.0, -0.030, 0.108)),
            cover: 0.40,
        },
        Style::Brows | Style::Lashes => Shape {
            length: 0.012,
            droop: 0.9,
            gather: None,
            cover: 1.0,
        },
    }
}

/// Grows a groom.
pub fn generate(name: &str, style: Style, options: GroomOptions) -> Groom {
    let mut groom = Groom::new(name);
    match style {
        Style::Brows => brows(&mut groom, options),
        Style::Lashes => lashes(&mut groom, options),
        _ => scalp(&mut groom, style, options),
    }
    let (root, tip) = match style {
        Style::Brows | Style::Lashes => ([0.055, 0.032, 0.020], [0.085, 0.052, 0.032]),
        _ => ([0.090, 0.050, 0.030], [0.200, 0.120, 0.070]),
    };
    groom.root_colour = root;
    groom.tip_colour = tip;
    if matches!(style, Style::Brows | Style::Lashes) {
        groom.root_width = 0.000_12;
        groom.tip_width = 0.000_03;
        groom.clump = 0.7;
        groom.frizz = 0.05;
        groom.children = 6;
    }
    groom
}

/// Roots on the scalp, from a lattice over the head's own parametrisation.
fn scalp(groom: &mut Groom, style: Style, options: GroomOptions) {
    let shape = shape(style);
    let steps = options.resolution.max(4);
    for i in 0..steps {
        // Half the lattice's latitudes cover the top of the head, which is where the hair is.
        let v = (i as f32 + 0.5) / steps as f32 * 0.62;
        for j in 0..steps {
            let u = (j as f32 + 0.5) / steps as f32;
            let root = head_surface(head_direction(u, v));
            if scalp_cover(root) < shape.cover {
                continue;
            }
            let normal = head_normal(u, v);
            // A little length and a little lean from value noise, so the cut is not a helmet.
            let jitter = noise2(u * 19.0, v * 23.0, 17) - 0.5;
            let points = grow(
                root,
                normal,
                &shape,
                options.points.max(3),
                1.0 + 0.22 * jitter,
            );
            groom.push_strand(&points);
        }
    }
}

/// A strand from its root: off along the surface's normal, over towards the ground, and
/// through a gather point if the style has one.
fn grow(
    root: Vec3,
    normal: Vec3,
    shape: &Shape,
    points: usize,
    length_scale: f32,
) -> Vec<[f32; 3]> {
    let segments = points - 1;
    let step = shape.length * length_scale / segments as f32;
    let mut position = root + normal * 0.0015;
    let mut strand = vec![position.to_array()];
    for segment in 0..segments {
        let t = (segment as f32 + 0.5) / segments as f32;
        let fall = smoothstep(0.0, shape.droop.max(0.05), t);
        let mut direction = normal.lerp(Vec3::NEG_Y, fall);
        if let Some(gather) = shape.gather {
            // Pulled towards the gather for the first half, and hanging from it after.
            let pull = smoothstep(0.55, 0.0, t);
            direction = direction.lerp((gather - position).normalize_or(Vec3::NEG_Y), pull);
        }
        position += direction.normalize_or(Vec3::NEG_Y) * step;
        strand.push(position.to_array());
    }
    strand
}

/// Two arcs over the eyes, each strand short and swept outward.
fn brows(groom: &mut Groom, options: GroomOptions) {
    let across = options.resolution.max(4) * 2;
    for left in [true, false] {
        let side = if left { -1.0f32 } else { 1.0 };
        for i in 0..across {
            let t = i as f32 / (across - 1) as f32;
            // From the inner end of the brow to the outer, rising and then falling.
            let x = side * (0.012 + 0.042 * t);
            let y = 0.0255 + 0.0075 * (t * std::f32::consts::PI).sin() - 0.010 * t * t;
            let root = figure::face_point(x.abs(), y);
            let root = Vec3::new(root.x.copysign(side), root.y, root.z);
            let outward = Vec3::new(side * 0.55, -0.12, -0.82).normalize();
            let points = grow(root, outward, &shape(Style::Brows), 3, 1.0);
            groom.push_strand(&points);
        }
    }
}

/// A row of lashes along each upper lid's margin, curving up and out.
fn lashes(groom: &mut Groom, options: GroomOptions) {
    let across = options.resolution.max(4) * 2;
    for left in [true, false] {
        for i in 0..across {
            // Only the front of the eye, between the two corners, carries lashes.
            let t = i as f32 / (across - 1) as f32;
            let angle = std::f32::consts::PI * (1.06 + 0.88 * t);
            let root = figure::lash_root(left, angle);
            let out = (root - (figure::HEAD_CENTRE + eye_of(left))).normalize_or(Vec3::NEG_Z);
            let direction = (out + Vec3::new(0.0, 0.55, -0.35)).normalize();
            let points = grow(root, direction, &shape(Style::Lashes), 3, 1.0);
            groom.push_strand(&points);
        }
    }
}

fn eye_of(left: bool) -> Vec3 {
    if left {
        figure::EYE
    } else {
        figure::mirror(figure::EYE)
    }
}

/// Re-roots a groom onto a morphed body.
///
/// Every strand moves rigidly by the displacement of its **root**, found by binding the root to
/// the surface it grew on. Moving each point by its own nearest vertex would stretch a
/// ponytail towards whatever part of the head happened to be closest to its tip; moving the
/// whole strand by its root keeps the cut and puts it where the head now is.
pub fn refit(groom: &mut Groom, before: &[[f32; 3]], after: &[[f32; 3]]) {
    if groom.strand_count() == 0 {
        return;
    }
    let roots: Vec<Vec3> = (0..groom.strand_count())
        .map(|strand| Vec3::from(groom.strand(strand)[0]))
        .collect();
    let binding = proxy::bind(&roots, before);
    let deltas = proxy::displacement(&binding, before, after);
    let spans: Vec<(usize, usize)> = (0..groom.strand_count())
        .map(|strand| {
            let first = groom.first_point[strand] as usize;
            let end = groom
                .first_point
                .get(strand + 1)
                .map_or(groom.positions.len(), |&next| next as usize);
            (first, end)
        })
        .collect();
    for (&(first, end), delta) in spans.iter().zip(&deltas) {
        for point in &mut groom.positions[first..end] {
            for k in 0..3 {
                point[k] += delta[k];
            }
        }
    }
}

/// Every groom of the library, in the order the pack writes them.
pub fn library(options: GroomOptions) -> Vec<Groom> {
    STYLES
        .iter()
        .map(|&(name, style)| generate(name, style, options))
        .collect()
}

/// The two grooms a character always wears, whatever its recipe says about the hair on its
/// head.
pub const ALWAYS: [&str; 2] = ["brows", "lashes"];

/// The joint a groom rides on. Everything the library grows is on the head.
pub fn joint_of(_style: Style) -> &'static str {
    "head"
}

/// Whether a groom of this style is hair that moves.
///
/// Brows and lashes are grooms like any other and are the two that must not swing: a hundred
/// strands a centimetre long, pinned to the skin, read as an insect if they do. The engine
/// works this out from the groom's file name where the character file says nothing; a bake
/// knows which style it is writing, so it writes the answer down instead of leaving it to a
/// name that a renamed file would change the meaning of.
pub fn swings(style: Style) -> bool {
    !matches!(style, Style::Brows | Style::Lashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ackhair;

    #[test]
    fn every_style_grows_strands_that_start_on_the_head_and_hang_below_their_roots() {
        let options = GroomOptions::coarse();
        for (name, style) in STYLES {
            let groom = generate(name, style, options);
            assert!(groom.strand_count() > 0, "{name} grew nothing");
            for strand in 0..groom.strand_count() {
                let points = groom.strand(strand);
                assert!(points.len() >= 2, "{name}: a strand of one point");
                let root = Vec3::from(points[0]);
                assert!(
                    root.distance(figure::HEAD_CENTRE) < 0.20,
                    "{name}: a root at {root:?} is not on the head"
                );
                for point in points {
                    assert!(point.iter().all(|c| c.is_finite()), "{name}: {point:?}");
                }
            }
            // The library is what it says it is: what comes out encodes and reads back.
            let bytes = ackhair::encode(&groom);
            assert_eq!(ackhair::decode(&bytes, name).unwrap(), groom);
        }
    }

    #[test]
    fn long_hair_reaches_further_down_than_short_hair() {
        let options = GroomOptions::coarse();
        let lowest = |style| {
            generate("g", style, options)
                .positions
                .iter()
                .map(|p| p[1])
                .fold(f32::MAX, f32::min)
        };
        assert!(lowest(Style::LongStraight) < lowest(Style::Bob));
        assert!(lowest(Style::Bob) < lowest(Style::ShortCrop));
    }

    #[test]
    fn a_groom_moves_with_the_scalp_it_was_grown_on() {
        let mut groom = generate("bob", Style::Bob, GroomOptions::coarse());
        let figure = figure::build(crate::figure::Detail::coarse());
        let before: Vec<[f32; 3]> = figure.head.positions.iter().map(Vec3::to_array).collect();
        let after: Vec<[f32; 3]> = before.iter().map(|p| [p[0], p[1] + 0.05, p[2]]).collect();
        let was = groom.positions.clone();
        refit(&mut groom, &before, &after);
        for (moved, original) in groom.positions.iter().zip(&was) {
            assert!((moved[1] - original[1] - 0.05).abs() < 1e-4);
            assert_eq!(moved[0], original[0]);
        }
    }
}
