//! Generated skin, and the eyes that go with it.
//!
//! Four maps, all arithmetic and all deterministic: a base colour atlas laid out over the
//! figure's charts, a map holding occlusion and roughness in the channels glTF wants them in, a
//! **tiling** micro-normal of pores that is applied through the second texture coordinate so
//! that it repeats rather than stretching over a whole body, and an iris.
//!
//! Colour comes from two numbers. `melanin` walks the base tone from the palest to the
//! darkest, along a ramp that darkens and desaturates together the way skin does rather than
//! simply going grey; `redness` adds the blood under it, most at the lips, the cheeks and the
//! knuckles, which is why those three are named here at all. Six presets stand along the ramp
//! so that a recipe can say `fair` and mean it.
//!
//! Every size is a parameter. A test bakes a 64-pixel atlas in a millisecond; the pack bakes
//! 1024 or 2048.

use ackee_asset::ImageData;
use serde::{Deserialize, Serialize};

use crate::figure::{
    ARM_CHART, FOOT_CHART, HAND_CHART, HEAD_CHART, HIPS_CHART, IRIS_CENTRE, IRIS_RADIUS, LEG_CHART,
    NECK_CHART, TORSO_CHART,
};
use crate::noise::{cells2, fbm3, noise2, noise2_tiling};
use crate::surface::{Chart, falloff, smoothstep};
use glam::Vec3;

/// A named point on the skin ramp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinPreset {
    pub name: &'static str,
    pub label: &'static str,
    pub melanin: f32,
    pub redness: f32,
    pub roughness: f32,
}

/// Six tones spanning the ramp, light to dark.
pub const SKIN_PRESETS: [SkinPreset; 6] = [
    SkinPreset {
        name: "porcelain",
        label: "Porcelain",
        melanin: 0.06,
        redness: 0.55,
        roughness: 0.48,
    },
    SkinPreset {
        name: "fair",
        label: "Fair",
        melanin: 0.20,
        redness: 0.45,
        roughness: 0.50,
    },
    SkinPreset {
        name: "olive",
        label: "Olive",
        melanin: 0.38,
        redness: 0.30,
        roughness: 0.52,
    },
    SkinPreset {
        name: "tan",
        label: "Tan",
        melanin: 0.55,
        redness: 0.26,
        roughness: 0.54,
    },
    SkinPreset {
        name: "brown",
        label: "Brown",
        melanin: 0.74,
        redness: 0.20,
        roughness: 0.56,
    },
    SkinPreset {
        name: "deep",
        label: "Deep",
        melanin: 0.92,
        redness: 0.15,
        roughness: 0.58,
    },
];

/// The preset of that name.
pub fn preset(name: &str) -> Option<&'static SkinPreset> {
    SKIN_PRESETS.iter().find(|preset| preset.name == name)
}

/// Six eye colours, as the linear RGB of the iris.
pub const EYE_COLOURS: [(&str, [f32; 3]); 6] = [
    ("brown", [0.135, 0.070, 0.030]),
    ("hazel", [0.220, 0.145, 0.055]),
    ("amber", [0.320, 0.190, 0.045]),
    ("green", [0.090, 0.180, 0.085]),
    ("blue", [0.075, 0.140, 0.230]),
    ("grey", [0.170, 0.185, 0.200]),
];

/// The eye colour of that name.
pub fn eye_colour(name: &str) -> Option<[f32; 3]> {
    EYE_COLOURS
        .iter()
        .find(|(colour, _)| *colour == name)
        .map(|(_, rgb)| *rgb)
}

/// What the maps are generated from: a preset, with anything the recipe overrode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SkinSettings {
    /// 0 is the palest tone on the ramp, 1 the darkest.
    pub melanin: f32,
    /// How much blood shows through, 0 to 1.
    pub redness: f32,
    /// The skin's roughness where it is neither oily nor dry.
    pub roughness: f32,
}

impl Default for SkinSettings {
    fn default() -> Self {
        Self::from(&SKIN_PRESETS[1])
    }
}

impl From<&SkinPreset> for SkinSettings {
    fn from(preset: &SkinPreset) -> Self {
        Self {
            melanin: preset.melanin,
            redness: preset.redness,
            roughness: preset.roughness,
        }
    }
}

/// How large the generated maps are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSizes {
    /// The skin atlas: base colour and the occlusion/roughness map.
    pub atlas: u32,
    /// The tiling pore map.
    pub micro: u32,
    pub iris: u32,
}

impl Default for MapSizes {
    fn default() -> Self {
        Self {
            atlas: 1024,
            // The pore map holds cells a few dozen across the tile and creases finer than
            // that, and a lattice sampled at four pixels a cell is the lattice plus aliasing.
            micro: 512,
            iris: 256,
        }
    }
}

impl MapSizes {
    /// Maps small enough for a test to bake in a moment.
    pub fn small() -> Self {
        Self {
            atlas: 64,
            micro: 32,
            iris: 32,
        }
    }
}

/// The maps a character's skin and eyes are shaded with.
#[derive(Debug, Clone, PartialEq)]
pub struct SkinMaps {
    /// sRGB.
    pub base_colour: ImageData,
    /// Occlusion in R, roughness in G, metallic (zero) in B.
    pub occlusion_roughness: ImageData,
    /// A tiling tangent-space normal map of pores.
    pub micro_normal: ImageData,
    /// sRGB, sampled with the eye's own chart.
    pub iris: ImageData,
}

/// Bakes every map.
pub fn bake(settings: &SkinSettings, iris_colour: [f32; 3], sizes: MapSizes) -> SkinMaps {
    SkinMaps {
        base_colour: base_colour(settings, sizes.atlas),
        occlusion_roughness: occlusion_roughness(settings, sizes.atlas),
        micro_normal: micro_normal(sizes.micro),
        iris: iris(iris_colour, sizes.iris),
    }
}

/// Where a texel falls on the figure, as far as the shading cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Face,
    Neck,
    Torso,
    Hips,
    Limb,
    Hand,
    Foot,
    Nowhere,
}

fn part_of(uv: [f32; 2]) -> (Part, [f32; 2]) {
    let charts: [(Part, Chart); 11] = [
        (Part::Face, HEAD_CHART),
        (Part::Neck, NECK_CHART),
        (Part::Torso, TORSO_CHART),
        (Part::Hips, HIPS_CHART),
        (Part::Limb, ARM_CHART[0]),
        (Part::Limb, ARM_CHART[1]),
        (Part::Limb, LEG_CHART[0]),
        (Part::Limb, LEG_CHART[1]),
        (Part::Hand, HAND_CHART[0]),
        (Part::Hand, HAND_CHART[1]),
        (Part::Foot, FOOT_CHART[0]),
    ];
    for (part, chart) in charts {
        if chart.contains(uv) {
            return (part, chart.local(uv));
        }
    }
    if FOOT_CHART[1].contains(uv) {
        return (Part::Foot, FOOT_CHART[1].local(uv));
    }
    (Part::Nowhere, [0.0, 0.0])
}

/// The tone of the skin before anything local happens to it, in linear RGB.
fn tone(settings: &SkinSettings) -> Vec3 {
    let light = Vec3::new(0.855, 0.680, 0.590);
    let dark = Vec3::new(0.155, 0.090, 0.062);
    let t = settings.melanin.clamp(0.0, 1.0).powf(0.85);
    light.lerp(dark, t)
}

/// A soft ellipse in a chart's own coordinates.
fn blob(local: [f32; 2], centre: [f32; 2], radius: [f32; 2]) -> f32 {
    let dx = (local[0] - centre[0]) / radius[0];
    let dy = (local[1] - centre[1]) / radius[1];
    falloff((dx * dx + dy * dy).sqrt(), 1.0)
}

/// How much blood shows at a texel: the lips most, then the cheeks, then the knuckles.
fn blush(part: Part, local: [f32; 2]) -> (f32, f32) {
    match part {
        // The head's chart runs `u` around the skull with the face at three quarters, and `v`
        // from the crown down to under the chin.
        Part::Face => {
            let lips = blob(local, [0.75, 0.875], [0.070, 0.035]);
            let cheeks = blob(local, [0.685, 0.795], [0.055, 0.060])
                + blob(local, [0.815, 0.795], [0.055, 0.060]);
            let nose = blob(local, [0.75, 0.760], [0.035, 0.045]);
            (lips, 0.55 * cheeks + 0.30 * nose)
        }
        Part::Hand => (0.0, 0.45 * blob(local, [0.5, 0.80], [0.60, 0.30])),
        Part::Foot => (0.0, 0.25),
        _ => (0.0, 0.0),
    }
}

/// The base colour atlas.
pub fn base_colour(settings: &SkinSettings, size: u32) -> ImageData {
    let base = tone(settings);
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let uv = [
                (x as f32 + 0.5) / size as f32,
                (y as f32 + 0.5) / size as f32,
            ];
            let (part, local) = part_of(uv);
            let mut colour = base;
            // A little unevenness, at two scales, so the skin is never flat.
            let grain = fbm3(Vec3::new(uv[0] * 34.0, uv[1] * 34.0, 0.5), 4, 11) - 0.5;
            let mottle = fbm3(Vec3::new(uv[0] * 7.0, uv[1] * 7.0, 2.5), 3, 23) - 0.5;
            colour *= 1.0 + 0.055 * grain + 0.075 * mottle;
            // The parts that see the sun are a shade darker than those that do not.
            let exposure = match part {
                Part::Face | Part::Hand => 0.06,
                Part::Neck => 0.03,
                Part::Torso | Part::Hips => -0.05,
                _ => 0.0,
            };
            colour *= 1.0 - exposure * settings.melanin.mul_add(-0.6, 1.0);
            let (lips, flush) = blush(part, local);
            let red = settings.redness.clamp(0.0, 1.0);
            // Lips take a colour of their own; the cheeks and knuckles only warm up.
            colour = colour.lerp(
                Vec3::new(0.420, 0.150, 0.140)
                    .lerp(Vec3::new(0.150, 0.060, 0.055), settings.melanin),
                lips * (0.35 + 0.35 * red),
            );
            colour += Vec3::new(0.055, -0.012, -0.018) * (flush * red);
            rgba8.extend_from_slice(&[
                to_srgb(colour.x),
                to_srgb(colour.y),
                to_srgb(colour.z),
                255,
            ]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// Occlusion in R, roughness in G, metallic in B — the channels glTF reads them from.
pub fn occlusion_roughness(settings: &SkinSettings, size: u32) -> ImageData {
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let uv = [
                (x as f32 + 0.5) / size as f32,
                (y as f32 + 0.5) / size as f32,
            ];
            let (part, local) = part_of(uv);
            // Where light has trouble reaching: the eye sockets, under the chin, the armpits
            // and between the fingers, all of which the charts put in known places.
            let mut occlusion: f32 = 1.0;
            if part == Part::Face {
                occlusion -= 0.35
                    * (blob(local, [0.700, 0.560], [0.045, 0.045])
                        + blob(local, [0.800, 0.560], [0.045, 0.045]));
                occlusion -= 0.30 * smoothstep(0.90, 1.0, local[1]);
            }
            if part == Part::Neck {
                occlusion -= 0.25 * smoothstep(0.25, 0.0, local[1]);
            }
            if part == Part::Limb {
                occlusion -= 0.20 * smoothstep(0.08, 0.0, local[1]);
            }
            occlusion -= 0.10 * (fbm3(Vec3::new(uv[0] * 12.0, uv[1] * 12.0, 4.5), 3, 31) - 0.5);
            // Oilier on the face, drier on the limbs, and never uniform.
            let mut roughness = settings.roughness;
            roughness += match part {
                Part::Face => -0.06,
                Part::Hand | Part::Foot => 0.10,
                _ => 0.0,
            };
            roughness += 0.05 * (noise2(uv[0] * 26.0, uv[1] * 26.0, 47) - 0.5);
            rgba8.extend_from_slice(&[to_byte(occlusion), to_byte(roughness), 0, 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// The same, for a base whose texture coordinates are not the generated figure's.
///
/// [`occlusion_roughness`] paints the eye sockets and the armpits by knowing where the charts
/// put them, and a base that arrived with its own layout puts them somewhere else — so an atlas
/// painted for the generated figure would darken a shoulder and gloss a shin. What is left that
/// is still true is the preset's roughness and a little grain, so that is all this writes:
/// occlusion at one, roughness from the numbers, and noise fine enough not to be a pattern.
pub fn plain_occlusion_roughness(settings: &SkinSettings, size: u32) -> ImageData {
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let uv = [
                (x as f32 + 0.5) / size as f32,
                (y as f32 + 0.5) / size as f32,
            ];
            let roughness =
                settings.roughness + 0.05 * (noise2(uv[0] * 26.0, uv[1] * 26.0, 47) - 0.5);
            rgba8.extend_from_slice(&[255, to_byte(roughness), 0, 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// The pore lattices: cells across one tile of the map, the seed that jitters them, and how
/// deep their pits go.
///
/// Three of them, at densities that share no common factor, because one lattice of pits is a
/// lattice however hard its points are jittered — the eye finds the row. Summing three that
/// never line up leaves pores of several sizes in no order at all, which is what skin has.
const PORE_LATTICES: [(i32, u32, f32); 3] = [(29, 5, 0.62), (43, 17, 0.36), (61, 29, 0.20)];

/// The microrelief: the fine lines that cross each other all over human skin.
///
/// Each family is a direction as whole cycles across the tile — whole, so the lines meet
/// themselves at the edge — with the seed of the noise that bends it and the depth of its cut.
/// The first two cross at about ninety degrees near thirty degrees off the texel grid, the
/// third lies across both at a shallower angle, and none of the three is axis-aligned, which
/// is the entire difference between skin and canvas.
const CREASE_LINES: [(f32, f32, u32, f32); 3] = [
    (13.0, 7.0, 41, 0.052),
    (7.0, -13.0, 53, 0.043),
    (17.0, 4.0, 67, 0.022),
];

/// The two lattices the creases are bent by, in cells across the tile, and how far each bends
/// them in radians.
///
/// A ruled line is a machine. Two bends rather than one because a single lattice moves a whole
/// neighbourhood of lines together, which is a wave and not a wander: the coarse one carries
/// the lines about, the fine one breaks each of them up, and between them a line never stays
/// parallel to its neighbour for long enough to read as weaving. A crease spacing is about
/// half a millimetre at the tiling a face is given, so it takes very little to hide.
const CREASE_WOBBLE: [(i32, f32); 2] = [(7, 3.1), (23, 1.5)];

/// The grain under everything: wrapping value noise at three densities, and its depth.
const GRAIN_LATTICES: [(i32, u32, f32); 3] = [(73, 83, 0.030), (113, 97, 0.020), (181, 101, 0.012)];

/// What the height field's slope is multiplied by on its way to a normal.
///
/// The slope is measured per unit of `u`, so the map has the same relief whatever size it is
/// baked at — the previous version scaled its own strength with its resolution, which is why a
/// pack map and a test map were two different surfaces.
const MICRO_RELIEF: f32 = 0.011;

/// A tiling tangent-space normal map of skin micro-structure: pores, microrelief and grain.
///
/// Every lattice behind it wraps over the tile, so the map meets itself exactly at every edge
/// and can be repeated over a body through
/// [`BakeOptions::micro_tiling`](crate::BakeOptions::micro_tiling) without a seam.
/// What it must *also* not do is look repeated, and that is the harder half: a single cell
/// lattice reads as a grid and a single value-noise lattice reads as a weave, which is how the
/// first version of this map put canvas over a face. Three pore lattices at coprime densities,
/// three families of creases at angles off the texel grid and three octaves of grain leave a
/// field with no direction in it and no period a viewer can find.
///
/// The height is in the same arbitrary units throughout: pits are negative, and only the slope
/// reaches the shader.
pub fn micro_normal(size: u32) -> ImageData {
    let height = |u: f32, v: f32| -> f32 {
        // Pores: a pit at each lattice point, steep-walled and small, so the highlight breaks
        // over them rather than the diffuse shading dimpling.
        let mut value = 0.0;
        for (cells, seed, depth) in PORE_LATTICES {
            let distance = cells2(u * cells as f32, v * cells as f32, cells, seed);
            value -= depth * (1.0 - distance).powi(5);
        }
        // The microrelief. `sin` folded about zero gives a valley with a flat between: a
        // crease is a cut, not a wave. The bend is a wrapping noise added to the phase, which
        // leaves the period exactly what it was while leaving the line nothing like straight.
        for (fu, fv, seed, depth) in CREASE_LINES {
            let mut bend = 0.0;
            for (cells, amount) in CREASE_WOBBLE {
                bend += amount
                    * (noise2_tiling(
                        u * cells as f32,
                        v * cells as f32,
                        cells,
                        seed ^ cells as u32,
                    ) - 0.5);
            }
            let phase = (fu * u + fv * v) * std::f32::consts::TAU + bend;
            // Where the line is drawn at all: another wrapping noise, so a crease fades out
            // along its own length instead of ruling the whole tile.
            let along = noise2_tiling(
                u * CREASE_WOBBLE[0].0 as f32 + 3.7,
                v * CREASE_WOBBLE[0].0 as f32 + 1.3,
                CREASE_WOBBLE[0].0,
                seed ^ 0x5bd1_e995,
            );
            value -= depth * (0.15 + 0.85 * along) * (1.0 - phase.sin().abs());
        }
        // Grain, fine enough to be under the pores rather than beside them.
        for (cells, seed, depth) in GRAIN_LATTICES {
            let n = noise2_tiling(u * cells as f32, v * cells as f32, cells, seed);
            value += depth * (n - 0.5);
        }
        value
    };
    let step = 1.0 / size as f32;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = ((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
            let dx = (height(u + step, v) - height(u - step, v)) * MICRO_RELIEF / (2.0 * step);
            let dy = (height(u, v + step) - height(u, v - step)) * MICRO_RELIEF / (2.0 * step);
            let normal = Vec3::new(-dx, -dy, 1.0).normalize();
            rgba8.extend_from_slice(&[
                to_byte(normal.x * 0.5 + 0.5),
                to_byte(normal.y * 0.5 + 0.5),
                to_byte(normal.z * 0.5 + 0.5),
                255,
            ]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// The pupil this crate paints, and the one it measures in somebody else's painting, as a
/// fraction of the iris's radius. It is what a material's `texture_pupil` is: the shader
/// stretches the disc inside it and squeezes the ring outside it to dilate the eye, and gets
/// the wrong answer for both if it is told the wrong number.
pub const PAINTED_PUPIL: f32 = 0.40;

/// How much darker the white of the eye is at the rim of the chart than at the pupil.
///
/// The white a lid leaves showing sits in the shadow of that lid, and no shadow map at this
/// scale resolves a millimetre of overhang. It is painted in rather than shaded because the
/// darkening is the same in every frame: it is where the eyeball is, not where the light is.
/// Without it the sclera is the brightest thing in a lit face, which is the single loudest tell
/// that a head is not a photograph.
const SCLERA_SHADING: f32 = 0.52;

/// The eye: a white with a hint of blood in it, an iris of radial fibres, a dark limbus around
/// the iris and a black pupil in the middle.
///
/// Painted into the chart [`crate::figure::eye_uv`] gives an eyeball: the pupil in the middle,
/// the iris a circle of [`crate::figure::IRIS_CHART_RADIUS`] around it and the back of the ball
/// spread around the rim.
pub fn iris(colour: [f32; 3], size: u32) -> ImageData {
    let colour = Vec3::from(colour);
    let sclera = Vec3::new(0.780, 0.755, 0.730);
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32;
            let v = (y as f32 + 0.5) / size as f32;
            let dx = (u - IRIS_CENTRE[0]) / IRIS_RADIUS[0];
            let dy = (v - IRIS_CENTRE[1]) / IRIS_RADIUS[1];
            let radius = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            // Veins in the white, faint and away from the iris.
            let veins = (fbm3(Vec3::new(u * 40.0, v * 40.0, 7.0), 3, 61) - 0.62).max(0.0);
            // The lids' own shadow on the white, which falls off the further round the ball a
            // point is from the pupil. `chart` is where in the chart's own disc the point sits,
            // 0 at the pupil and 1 at the back of the ball.
            let chart = ((u - IRIS_CENTRE[0]).hypot(v - IRIS_CENTRE[1]) * 2.0).min(1.0);
            let lids = 1.0 - SCLERA_SHADING * smoothstep(0.30, 0.72, chart);
            let mut pixel = (sclera + Vec3::new(0.30, -0.06, -0.06) * veins * 1.6) * lids;
            if radius < 1.06 {
                // Fibres: a fixed number of spokes, roughened by noise so they are not a fan.
                let fibre = noise2(angle.cos() * 6.0, angle.sin() * 6.0, 71);
                let spokes = ((angle * 24.0).cos() * 0.5 + 0.5) * 0.35 + fibre * 0.35;
                let mut eye = colour * (0.70 + 0.85 * spokes * radius);
                // The limbus: a dark ring where the iris meets the white.
                eye = eye.lerp(colour * 0.25, smoothstep(0.72, 1.02, radius));
                // The pupil.
                eye = eye.lerp(
                    Vec3::splat(0.012),
                    smoothstep(PAINTED_PUPIL + 0.06, PAINTED_PUPIL - 0.06, radius),
                );
                pixel = pixel.lerp(eye, smoothstep(1.06, 0.98, radius));
            }
            rgba8.extend_from_slice(&[to_srgb(pixel.x), to_srgb(pixel.y), to_srgb(pixel.z), 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// Linear to sRGB, as a byte.
fn to_srgb(value: f32) -> u8 {
    let v = value.clamp(0.0, 1.0);
    let encoded = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    to_byte(encoded)
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_presets_walk_the_ramp_from_light_to_dark() {
        assert_eq!(SKIN_PRESETS.len(), 6);
        let mut last = -1.0;
        for entry in SKIN_PRESETS {
            assert!(entry.melanin > last, "{} is out of order", entry.name);
            last = entry.melanin;
        }
        let lightest = base_colour(&SkinSettings::from(&SKIN_PRESETS[0]), 64);
        let darkest = base_colour(&SkinSettings::from(&SKIN_PRESETS[5]), 64);
        let mean =
            |image: &ImageData| image.rgba8.chunks(4).map(|p| p[0] as u32).sum::<u32>() / (64 * 64);
        assert!(mean(&lightest) > mean(&darkest) + 40, "the ramp is a ramp");
    }

    #[test]
    fn the_maps_are_the_size_they_are_asked_for_and_come_out_the_same_twice() {
        let settings = SkinSettings::default();
        let maps = bake(&settings, eye_colour("green").unwrap(), MapSizes::small());
        assert_eq!(maps.base_colour.width, 64);
        assert_eq!(maps.occlusion_roughness.rgba8.len(), 64 * 64 * 4);
        assert_eq!(maps.micro_normal.width, 32);
        assert_eq!(maps.iris.width, 32);
        assert_eq!(
            maps,
            bake(&settings, eye_colour("green").unwrap(), MapSizes::small())
        );
        // The pore map is a normal map: every texel points out of the surface, and the two
        // lattices behind it wrap (which `noise` tests directly), so it repeats with no seam.
        let micro = micro_normal(64);
        for y in 0..64 {
            for x in 0..64 {
                let pixel = micro.pixel(x, y);
                assert!(pixel[2] > 150, "a pore normal points sideways: {pixel:?}");
            }
        }
    }

    #[test]
    fn the_iris_is_darkest_at_its_pupil_and_lightest_in_the_white() {
        let image = iris(eye_colour("blue").unwrap(), 128);
        let at = |u: f32, v: f32| {
            let p = image.pixel((u * 128.0) as u32, (v * 128.0) as u32);
            p[0] as u32 + p[1] as u32 + p[2] as u32
        };
        let pupil = at(IRIS_CENTRE[0], IRIS_CENTRE[1]);
        let iris_edge = at(IRIS_CENTRE[0] + IRIS_RADIUS[0] * 0.8, IRIS_CENTRE[1]);
        let white = at(0.25, 0.5);
        assert!(pupil < iris_edge, "{pupil} {iris_edge}");
        assert!(iris_edge < white, "{iris_edge} {white}");
    }

    #[test]
    fn eye_colours_and_skin_presets_are_found_by_name() {
        assert!(preset("olive").is_some());
        assert!(preset("mauve").is_none());
        assert!(eye_colour("hazel").is_some());
        assert!(eye_colour("violet").is_none());
    }
}
