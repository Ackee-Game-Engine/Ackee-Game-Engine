//! Terrain generator graphs (`*.terraingen.ron`, Phase 51b).
//!
//! A graph is a list of named nodes, each an operation on the fields its inputs name, ending in
//! outputs: the height, splat weights by layer, foliage density and a biome map. Fields are
//! normalized heights (0 at the bottom of the terrain's range, 1 at the top) or masks (0 to 1).
//!
//! ```ron
//! (
//!     seed: 7,
//!     world_size: 2048.0,
//!     height_range: 400.0,
//!     tiles: (4, 4),
//!     nodes: [
//!         (name: "base", op: Fbm(frequency: 3.0, octaves: 6)),
//!         (name: "island", op: IslandFalloff(radius: 0.45, power: 2.0)),
//!         (name: "land", op: Multiply(a: "base01", b: "island")),
//!         ...
//!     ],
//!     outputs: (height: "eroded", splat: [(layer: 1, mask: "steep")]),
//! )
//! ```
//!
//! **Evaluation is per tile.** Every tile is evaluated over itself plus a margin of
//! [`MARGIN`] samples on each side, and the tile's own samples are kept. Point operations
//! (noise, shapes, arithmetic) give the same value at a sample whatever region it is in;
//! neighbourhood operations (blur, erosion, flow) see the margin, so they run smoothly across
//! tile edges. Because the unit of evaluation is always one tile with its margin, a tile
//! evaluated alone is byte-identical to the same tile evaluated in a batch with its neighbours,
//! and a 16 km terrain is evaluated a tile at a time.

use std::collections::HashMap;

use ackee_terrain::{CELL_RESOLUTION, VERTEX_RESOLUTION};
use serde::{Deserialize, Serialize};

use crate::erosion::{self, Hydraulic};
use crate::field::Field;
use crate::hydrology;
use crate::math as m;
use crate::noise::{self, Fractal};

/// Samples evaluated beyond each side of a tile.
pub const MARGIN: usize = 32;

fn one() -> f32 {
    1.0
}
fn two() -> f32 {
    2.0
}
fn half() -> f32 {
    0.5
}
fn six() -> u32 {
    6
}

/// An operation and its parameters; inputs are other nodes' names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Op {
    // ----- Noise: frequency in cycles across the whole terrain's width -----
    Fbm {
        frequency: f32,
        #[serde(default = "six")]
        octaves: u32,
        #[serde(default = "two")]
        lacunarity: f32,
        #[serde(default = "half")]
        gain: f32,
    },
    Ridged {
        frequency: f32,
        #[serde(default = "six")]
        octaves: u32,
        #[serde(default = "two")]
        lacunarity: f32,
        #[serde(default = "half")]
        gain: f32,
    },
    Billow {
        frequency: f32,
        #[serde(default = "six")]
        octaves: u32,
        #[serde(default = "two")]
        lacunarity: f32,
        #[serde(default = "half")]
        gain: f32,
    },
    Worley {
        frequency: f32,
        #[serde(default = "one")]
        jitter: f32,
    },
    /// `input` read at positions pushed by noise of `frequency`, up to `strength` of the
    /// terrain's width.
    DomainWarp {
        input: String,
        frequency: f32,
        strength: f32,
        #[serde(default)]
        curl: bool,
    },
    Constant(f32),
    /// 0 at `from` rising to 1 at `to` (positions as fractions of the terrain), clamped: a
    /// straight slope to shape valleys and coasts with a curve.
    Ramp {
        from: (f32, f32),
        to: (f32, f32),
    },

    // ----- Shapes: positions as fractions of the terrain, (0, 0) the -X -Z corner -----
    /// 1 inside `radius` of the centre, falling to 0 at the edges by `power`.
    IslandFalloff {
        radius: f32,
        #[serde(default = "two")]
        power: f32,
    },
    Mountain {
        center: (f32, f32),
        radius: f32,
        height: f32,
    },
    Crater {
        center: (f32, f32),
        radius: f32,
        depth: f32,
        #[serde(default)]
        rim: f32,
    },
    /// `input` flattened above `height` into a tableland, `sharpness` how abrupt the edge.
    Plateau {
        input: String,
        height: f32,
        #[serde(default = "two")]
        sharpness: f32,
    },
    /// A greyscale image (beside the graph) laid over the terrain at `center`, `size` of its
    /// width, scaled to `height`.
    Stamp {
        image: String,
        center: (f32, f32),
        size: f32,
        height: f32,
    },

    // ----- Combine -----
    Add {
        a: String,
        b: String,
    },
    Subtract {
        a: String,
        b: String,
    },
    Multiply {
        a: String,
        b: String,
    },
    Max {
        a: String,
        b: String,
    },
    Min {
        a: String,
        b: String,
    },
    Lerp {
        a: String,
        b: String,
        t: String,
    },
    /// `input` where `mask` is 1, `otherwise` where it is 0.
    Mask {
        input: String,
        mask: String,
        otherwise: String,
    },
    /// `input * scale + offset`.
    Scale {
        input: String,
        #[serde(default = "one")]
        scale: f32,
        #[serde(default)]
        offset: f32,
    },

    // ----- Filters -----
    Terrace {
        input: String,
        steps: u32,
        #[serde(default = "half")]
        sharpness: f32,
    },
    /// A piecewise-linear curve through `points` (input, output), sorted by input.
    Curve {
        input: String,
        points: Vec<(f32, f32)>,
    },
    Blur {
        input: String,
        radius: u32,
    },
    Clamp {
        input: String,
        min: f32,
        max: f32,
    },
    Level {
        input: String,
        in_min: f32,
        in_max: f32,
        #[serde(default)]
        out_min: f32,
        #[serde(default = "one")]
        out_max: f32,
    },

    // ----- Erosion -----
    HydraulicErosion {
        input: String,
        #[serde(default)]
        settings: Hydraulic,
    },
    ThermalErosion {
        input: String,
        iterations: u32,
        /// The angle of repose, in degrees.
        angle: f32,
    },
    DropletErosion {
        input: String,
        /// Drops for each tile.
        droplets: u32,
        #[serde(default = "lifetime")]
        lifetime: u32,
    },
    /// Where the erosion `eroded` wore ground away from `before`, or laid it down.
    Wear {
        before: String,
        eroded: String,
    },
    Deposition {
        before: String,
        eroded: String,
    },

    // ----- Hydrology -----
    /// How much water gathers at each sample, 0 to 1 (log-scaled).
    FlowAccumulation {
        input: String,
    },
    /// `input` carved by up to `depth` (normalized) where the flow passes `threshold`.
    RiverCarve {
        input: String,
        threshold: f32,
        depth: f32,
    },

    // ----- Selectors, 0 to 1 -----
    /// 1 where the slope is between `min` and `max` degrees, fading over `blend` degrees.
    Slope {
        input: String,
        min: f32,
        max: f32,
        #[serde(default = "five")]
        blend: f32,
    },
    /// 1 where `input` is between `min` and `max`, fading over `blend`.
    Height {
        input: String,
        min: f32,
        max: f32,
        #[serde(default)]
        blend: f32,
    },
    /// Convexity: positive on ridges, negative in hollows, scaled to about -1 to 1.
    Curvature {
        input: String,
    },

    // ----- Biomes -----
    /// The biome index at each sample, from the height and a moisture mask (flow, say), by
    /// the table's first match (Phase 51e).
    Biomes {
        height: String,
        moisture: String,
        table: crate::scatter::BiomeTable,
    },
}

fn lifetime() -> u32 {
    48
}
fn five() -> f32 {
    5.0
}

/// A node: its name and what it does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub op: Op,
}

/// A splat output: which layer a mask paints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplatOutput {
    pub layer: usize,
    pub mask: String,
}

/// What a graph produces, by node name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outputs {
    pub height: String,
    /// Layer weights, normalized per sample with layer 0 taking what is left.
    pub splat: Vec<SplatOutput>,
    pub density: Option<String>,
    /// A field quantized into biome indices: 0 below 1/n, n-1 at the top (see
    /// [`Graph::biomes`]).
    pub biome: Option<String>,
}

/// A `*.terraingen.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub seed: u32,
    /// The terrain's size along X, in metres.
    pub world_size: f32,
    /// What a normalized height of 1 is, in metres.
    pub height_range: f32,
    pub tiles: (u32, u32),
    pub nodes: Vec<Node>,
    pub outputs: Outputs,
    /// How many biomes the biome output is cut into.
    #[serde(default = "three")]
    pub biomes: u32,
}

fn three() -> u32 {
    3
}

/// One tile's fields: the height and every output.
#[derive(Debug, Clone, PartialEq)]
pub struct TileFields {
    pub height: Field,
    pub splat: Vec<(usize, Field)>,
    pub density: Option<Field>,
    pub biome: Option<Field>,
}

/// Images a graph's stamps read, by name.
pub type Images = HashMap<String, image::GrayImage>;

impl Graph {
    pub fn parse(text: &str) -> Result<Self, String> {
        let graph: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        graph.check()?;
        Ok(graph)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a graph serializes")
    }

    /// The names a node reads.
    fn inputs(op: &Op) -> Vec<&str> {
        use Op::*;
        match op {
            Fbm { .. }
            | Ridged { .. }
            | Billow { .. }
            | Worley { .. }
            | Constant(_)
            | Ramp { .. }
            | IslandFalloff { .. }
            | Mountain { .. }
            | Crater { .. }
            | Stamp { .. } => vec![],
            DomainWarp { input, .. }
            | Plateau { input, .. }
            | Scale { input, .. }
            | Terrace { input, .. }
            | Curve { input, .. }
            | Blur { input, .. }
            | Clamp { input, .. }
            | Level { input, .. }
            | HydraulicErosion { input, .. }
            | ThermalErosion { input, .. }
            | DropletErosion { input, .. }
            | FlowAccumulation { input }
            | RiverCarve { input, .. }
            | Slope { input, .. }
            | Height { input, .. }
            | Curvature { input } => vec![input],
            Add { a, b } | Subtract { a, b } | Multiply { a, b } | Max { a, b } | Min { a, b } => {
                vec![a, b]
            }
            Lerp { a, b, t } => vec![a, b, t],
            Mask {
                input,
                mask,
                otherwise,
            } => vec![input, mask, otherwise],
            Wear { before, eroded } | Deposition { before, eroded } => vec![before, eroded],
            Biomes {
                height, moisture, ..
            } => vec![height, moisture],
        }
    }

    /// Every input names an earlier node, every output a node, and there are tiles.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for node in &self.nodes {
            for input in Self::inputs(&node.op) {
                if !seen.contains(input) {
                    return Err(format!(
                        "`{}` reads `{input}`, which is not a node before it",
                        node.name
                    ));
                }
            }
            if !seen.insert(node.name.as_str()) {
                return Err(format!("two nodes are named `{}`", node.name));
            }
        }
        let outputs = std::iter::once(&self.outputs.height)
            .chain(self.outputs.splat.iter().map(|s| &s.mask))
            .chain(&self.outputs.density)
            .chain(&self.outputs.biome);
        for output in outputs {
            if !seen.contains(output.as_str()) {
                return Err(format!("the output `{output}` is not a node"));
            }
        }
        if self.tiles.0 == 0 || self.tiles.1 == 0 || self.world_size <= 0.0 {
            return Err("a graph needs tiles and a world size".into());
        }
        Ok(())
    }

    /// Samples across the whole terrain along X (the noise's frame).
    fn samples_x(&self) -> f32 {
        (self.tiles.0 * CELL_RESOLUTION) as f32
    }

    /// Metres between samples.
    pub fn spacing(&self) -> f32 {
        self.world_size / self.samples_x()
    }

    /// One tile's fields: the tile's 257 × 257 samples, evaluated with its margin.
    pub fn evaluate_tile(&self, x: u32, z: u32, images: &Images) -> Result<TileFields, String> {
        let size = VERTEX_RESOLUTION as usize + 2 * MARGIN;
        let origin = (
            i64::from(x * CELL_RESOLUTION) - MARGIN as i64,
            i64::from(z * CELL_RESOLUTION) - MARGIN as i64,
        );
        let fields = self.evaluate_region(origin, size, size, images, (x, z))?;
        let keep = |field: &Field| {
            field.crop(
                MARGIN,
                MARGIN,
                VERTEX_RESOLUTION as usize,
                VERTEX_RESOLUTION as usize,
            )
        };
        let get = |name: &str| {
            fields
                .get(name)
                .map(keep)
                .ok_or_else(|| format!("no node `{name}`"))
        };
        Ok(TileFields {
            height: get(&self.outputs.height)?,
            splat: self
                .outputs
                .splat
                .iter()
                .map(|s| Ok((s.layer, get(&s.mask)?)))
                .collect::<Result<_, String>>()?,
            density: self.outputs.density.as_deref().map(get).transpose()?,
            biome: self.outputs.biome.as_deref().map(get).transpose()?,
        })
    }

    /// Every node over a region.
    fn evaluate_region(
        &self,
        origin: (i64, i64),
        width: usize,
        height: usize,
        images: &Images,
        tile: (u32, u32),
    ) -> Result<HashMap<String, Field>, String> {
        let mut fields: HashMap<String, Field> = HashMap::new();
        let n = self.samples_x();
        let seed = self.seed;
        let spacing = self.spacing();
        let range = self.height_range;
        // A sample's position as a fraction of the terrain's width (both axes, so it is square).
        let at = move |x: i64, z: i64| (x as f32 / n, z as f32 / n);
        let positional = |f: &(dyn Fn(f32, f32) -> f32 + Sync)| {
            Field::from_fn(origin, width, height, |x, z| {
                let (u, v) = at(x, z);
                f(u, v)
            })
        };
        for (index, node) in self.nodes.iter().enumerate() {
            let node_seed = seed.wrapping_add(index as u32 * 1_000_003);
            let input = |name: &String| fields.get(name).expect("checked: an earlier node");
            use Op::*;
            let field = match &node.op {
                Fbm {
                    frequency,
                    octaves,
                    lacunarity,
                    gain,
                }
                | Ridged {
                    frequency,
                    octaves,
                    lacunarity,
                    gain,
                }
                | Billow {
                    frequency,
                    octaves,
                    lacunarity,
                    gain,
                } => {
                    let kind = match node.op {
                        Fbm { .. } => Fractal::Fbm,
                        Ridged { .. } => Fractal::Ridged,
                        _ => Fractal::Billow,
                    };
                    let (f, o, l, g) = (*frequency, *octaves, *lacunarity, *gain);
                    positional(&|u, v| {
                        let value = noise::fractal(kind, u * f, v * f, node_seed, o, l, g);
                        // Fbm runs -1..1; bring every kind to 0..1.
                        if kind == Fractal::Fbm {
                            value * 0.5 + 0.5
                        } else {
                            value
                        }
                    })
                }
                Worley { frequency, jitter } => {
                    let (f, j) = (*frequency, *jitter);
                    positional(&|u, v| noise::worley(u * f, v * f, node_seed, j))
                }
                DomainWarp {
                    input: source,
                    frequency,
                    strength,
                    curl,
                } => {
                    // Read the source again at warped positions: a point operation over the
                    // source's own definition, so it is evaluated by re-running the graph up to
                    // the source at each warped point would be too slow; instead the source
                    // field is sampled bilinearly, clamped to the region (the margin keeps the
                    // tile's own samples inside it for warps up to the margin).
                    let src = input(source);
                    let (f, s, c) = (*frequency, *strength, *curl);
                    let reach = s * n;
                    Field::from_fn(origin, width, height, |x, z| {
                        let (u, v) = at(x, z);
                        let (dx, dz) = if c {
                            noise::curl(u * f, v * f, node_seed)
                        } else {
                            (
                                noise::perlin(u * f, v * f, node_seed),
                                noise::perlin(u * f + 31.7, v * f + 17.3, node_seed),
                            )
                        };
                        let sx = (x - origin.0) as f32 + dx * reach;
                        let sz = (z - origin.1) as f32 + dz * reach;
                        bilinear(src, sx, sz)
                    })
                }
                Constant(value) => Field::new(origin, width, height, *value),
                Ramp { from, to } => {
                    let (a, b) = (*from, *to);
                    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
                    let length = (dx * dx + dz * dz).max(1e-12);
                    positional(&|u, v| (((u - a.0) * dx + (v - a.1) * dz) / length).clamp(0.0, 1.0))
                }
                IslandFalloff { radius, power } => {
                    let (r, p) = (*radius, *power);
                    let depth = self.tiles.1 as f32 / self.tiles.0 as f32;
                    positional(&|u, v| {
                        let (dx, dz) = (u - 0.5, v - depth * 0.5);
                        let d = (dx * dx + dz * dz).sqrt();
                        let t = ((0.5 - d) / (0.5 - r).max(1e-3)).clamp(0.0, 1.0);
                        if d <= r { 1.0 } else { m::powf(t, p) }
                    })
                }
                Mountain {
                    center,
                    radius,
                    height: h,
                } => {
                    let (c, r, h) = (*center, *radius, *h);
                    positional(&|u, v| {
                        let d = (m::sq(u - c.0) + m::sq(v - c.1)).sqrt() / r.max(1e-4);
                        // A smooth cone: cos² falloff to the radius.
                        if d >= 1.0 {
                            0.0
                        } else {
                            h * m::sq(m::cos(d * std::f32::consts::FRAC_PI_2))
                        }
                    })
                }
                Crater {
                    center,
                    radius,
                    depth,
                    rim,
                } => {
                    let (c, r, d0, rim) = (*center, *radius, *depth, *rim);
                    positional(&|u, v| {
                        let d = (m::sq(u - c.0) + m::sq(v - c.1)).sqrt() / r.max(1e-4);
                        if d < 1.0 {
                            -d0 * (1.0 - d * d) + rim * m::sq(d * d * d)
                        } else {
                            rim * m::exp(-(d - 1.0) * 4.0)
                        }
                    })
                }
                Plateau {
                    input: source,
                    height: h,
                    sharpness,
                } => {
                    let (h, k) = (*h, *sharpness);
                    input(source).map(|v| {
                        if v <= h {
                            v
                        } else {
                            h + (v - h) / (1.0 + k * (v - h) * 10.0)
                        }
                    })
                }
                Stamp {
                    image,
                    center,
                    size,
                    height: h,
                } => {
                    let picture = images
                        .get(image)
                        .ok_or_else(|| format!("`{}`: no stamp image `{image}`", node.name))?;
                    let (c, s, h) = (*center, *size, *h);
                    let (iw, ih) = (picture.width() as f32, picture.height() as f32);
                    positional(&|u, v| {
                        let px = ((u - c.0) / s + 0.5) * iw;
                        let pz = ((v - c.1) / s + 0.5) * ih;
                        if px < 0.0 || pz < 0.0 || px >= iw || pz >= ih {
                            return 0.0;
                        }
                        f32::from(picture.get_pixel(px as u32, pz as u32).0[0]) / 255.0 * h
                    })
                }
                Add { a, b } => input(a).zip(input(b), |x, y| x + y),
                Subtract { a, b } => input(a).zip(input(b), |x, y| x - y),
                Multiply { a, b } => input(a).zip(input(b), |x, y| x * y),
                Max { a, b } => input(a).zip(input(b), f32::max),
                Min { a, b } => input(a).zip(input(b), f32::min),
                Lerp { a, b, t } => {
                    let ab = input(a).zip(input(b), |x, y| y - x);
                    let base = input(a);
                    let weights = input(t);
                    Field {
                        data: base
                            .data
                            .iter()
                            .zip(&ab.data)
                            .zip(&weights.data)
                            .map(|((&x, &d), &w)| x + d * w.clamp(0.0, 1.0))
                            .collect(),
                        ..base.clone()
                    }
                }
                Mask {
                    input: source,
                    mask,
                    otherwise,
                } => {
                    let (s, m, o) = (input(source), input(mask), input(otherwise));
                    Field {
                        data: s
                            .data
                            .iter()
                            .zip(&m.data)
                            .zip(&o.data)
                            .map(|((&s, &m), &o)| o + (s - o) * m.clamp(0.0, 1.0))
                            .collect(),
                        ..s.clone()
                    }
                }
                Scale {
                    input: source,
                    scale,
                    offset,
                } => {
                    let (k, o) = (*scale, *offset);
                    input(source).map(|v| v * k + o)
                }
                Terrace {
                    input: source,
                    steps,
                    sharpness,
                } => {
                    let (n, s) = (*steps.max(&1) as f32, sharpness.clamp(0.0, 1.0));
                    input(source).map(|v| {
                        let scaled = v * n;
                        let base = scaled.floor();
                        let t = scaled - base;
                        // Flat treads with a smoothstep riser, as sharp as asked.
                        let edge = (t - (1.0 - s * 0.9)).max(0.0) / (s * 0.9).max(1e-3);
                        let riser = edge * edge * (3.0 - 2.0 * edge);
                        (base + riser) / n
                    })
                }
                Curve {
                    input: source,
                    points,
                } => {
                    let points = points.clone();
                    input(source).map(|v| curve(&points, v))
                }
                Blur {
                    input: source,
                    radius,
                } => blur(input(source), *radius as usize),
                Clamp {
                    input: source,
                    min,
                    max,
                } => {
                    let (lo, hi) = (*min, *max);
                    input(source).map(|v| v.clamp(lo, hi))
                }
                Level {
                    input: source,
                    in_min,
                    in_max,
                    out_min,
                    out_max,
                } => {
                    let (a, b, c, d) = (*in_min, *in_max, *out_min, *out_max);
                    input(source)
                        .map(|v| c + (d - c) * ((v - a) / (b - a).max(1e-6)).clamp(0.0, 1.0))
                }
                HydraulicErosion {
                    input: source,
                    settings,
                } => erosion::hydraulic(input(source), spacing, range, *settings).height,
                ThermalErosion {
                    input: source,
                    iterations,
                    angle,
                } => erosion::thermal(input(source), spacing, range, *iterations, *angle).height,
                DropletErosion {
                    input: source,
                    droplets,
                    lifetime,
                } => {
                    // Seeded by the tile, so a tile's drops are its own wherever it is evaluated.
                    let tile_seed = node_seed
                        ^ (tile.0.wrapping_mul(73_856_093) ^ tile.1.wrapping_mul(19_349_663));
                    erosion::droplets(input(source), *droplets, *lifetime, tile_seed).height
                }
                Wear { before, eroded } => {
                    input(before).zip(input(eroded), |b, a| ((b - a) * 20.0).clamp(0.0, 1.0))
                }
                Deposition { before, eroded } => {
                    input(before).zip(input(eroded), |b, a| ((a - b) * 20.0).clamp(0.0, 1.0))
                }
                FlowAccumulation { input: source } => hydrology::flow_accumulation(input(source)),
                RiverCarve {
                    input: source,
                    threshold,
                    depth,
                } => {
                    let flow = hydrology::flow_accumulation(input(source));
                    let (t, d) = (*threshold, *depth);
                    input(source).zip(&flow, |h, f| {
                        h - d * ((f - t) / (1.0 - t).max(1e-3)).clamp(0.0, 1.0)
                    })
                }
                Slope {
                    input: source,
                    min,
                    max,
                    blend,
                } => {
                    let degrees = slope_degrees(input(source), spacing, range);
                    let (lo, hi, b) = (*min, *max, blend.max(1e-3));
                    degrees.map(|s| band(s, lo, hi, b))
                }
                Height {
                    input: source,
                    min,
                    max,
                    blend,
                } => {
                    let (lo, hi, b) = (*min, *max, blend.max(1e-6));
                    input(source).map(|v| band(v, lo, hi, b))
                }
                Curvature { input: source } => curvature_of(input(source), spacing, range),
                Biomes {
                    height: h,
                    moisture,
                    table,
                } => table.classify(input(h), input(moisture)),
            };
            fields.insert(node.name.clone(), field);
        }
        Ok(fields)
    }
}

/// 1 inside `lo..=hi`, fading to 0 over `blend` outside it.
fn band(v: f32, lo: f32, hi: f32, blend: f32) -> f32 {
    if v < lo {
        (1.0 - (lo - v) / blend).max(0.0)
    } else if v > hi {
        (1.0 - (v - hi) / blend).max(0.0)
    } else {
        1.0
    }
}

fn curve(points: &[(f32, f32)], v: f32) -> f32 {
    match points {
        [] => v,
        [only] => only.1,
        _ => {
            if v <= points[0].0 {
                return points[0].1;
            }
            for pair in points.windows(2) {
                let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
                if v <= x1 {
                    return y0 + (y1 - y0) * (v - x0) / (x1 - x0).max(1e-6);
                }
            }
            points.last().expect("two or more").1
        }
    }
}

/// Bilinear read of a field at a position in its own samples, clamped to its edges.
pub fn bilinear(field: &Field, x: f32, z: f32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let (ix, iz) = (x0 as i64, z0 as i64);
    let a = field.get_clamped(ix, iz);
    let b = field.get_clamped(ix + 1, iz);
    let c = field.get_clamped(ix, iz + 1);
    let d = field.get_clamped(ix + 1, iz + 1);
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    top + (bottom - top) * fz
}

/// A box blur of `radius` samples, separable, edges clamped.
fn blur(field: &Field, radius: usize) -> Field {
    if radius == 0 {
        return field.clone();
    }
    let (w, h) = (field.width, field.height);
    let r = radius as i64;
    let mut across = field.clone();
    for z in 0..h {
        for x in 0..w {
            let mut sum = 0.0;
            for k in -r..=r {
                sum += field.get_clamped(x as i64 + k, z as i64);
            }
            across.set(x, z, sum / (2 * r + 1) as f32);
        }
    }
    let mut out = across.clone();
    for z in 0..h {
        for x in 0..w {
            let mut sum = 0.0;
            for k in -r..=r {
                sum += across.get_clamped(x as i64, z as i64 + k);
            }
            out.set(x, z, sum / (2 * r + 1) as f32);
        }
    }
    out
}

/// The slope at each sample, in degrees.
pub fn slope_degrees(height: &Field, spacing: f32, range: f32) -> Field {
    let mut out = height.same_shape(0.0);
    for z in 0..height.height as i64 {
        for x in 0..height.width as i64 {
            let gx = (height.get_clamped(x + 1, z) - height.get_clamped(x - 1, z)) * range
                / (2.0 * spacing);
            let gz = (height.get_clamped(x, z + 1) - height.get_clamped(x, z - 1)) * range
                / (2.0 * spacing);
            out.set(
                x as usize,
                z as usize,
                m::atan((gx * gx + gz * gz).sqrt()).to_degrees(),
            );
        }
    }
    out
}

/// Convexity at each sample, about -1 (hollows) to 1 (ridges).
pub fn curvature_of(height: &Field, spacing: f32, range: f32) -> Field {
    let mut out = height.same_shape(0.0);
    for z in 0..height.height as i64 {
        for x in 0..height.width as i64 {
            let here = height.get_clamped(x, z);
            let laplacian = height.get_clamped(x + 1, z)
                + height.get_clamped(x - 1, z)
                + height.get_clamped(x, z + 1)
                + height.get_clamped(x, z - 1)
                - 4.0 * here;
            // Convex (a ridge) is positive.
            let value = -laplacian * range / (spacing * spacing) * 2.0;
            out.set(x as usize, z as usize, value.clamp(-1.0, 1.0));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample_graph() -> Graph {
        Graph::parse(
            r#"(
                seed: 7,
                world_size: 1024.0,
                height_range: 300.0,
                tiles: (2, 2),
                nodes: [
                    (name: "base", op: Fbm(frequency: 4.0, octaves: 5)),
                    (name: "ridges", op: Ridged(frequency: 3.0)),
                    (name: "island", op: IslandFalloff(radius: 0.3)),
                    (name: "mix", op: Lerp(a: "base", b: "ridges", t: "island")),
                    (name: "shaped", op: Multiply(a: "mix", b: "island")),
                    (name: "warped", op: DomainWarp(input: "shaped", frequency: 2.0, strength: 0.01)),
                    (name: "worn", op: ThermalErosion(input: "warped", iterations: 10, angle: 35.0)),
                    (name: "gullies", op: DropletErosion(input: "worn", droplets: 400)),
                    (name: "rivers", op: RiverCarve(input: "gullies", threshold: 0.7, depth: 0.01)),
                    (name: "steep", op: Slope(input: "rivers", min: 35.0, max: 90.0)),
                    (name: "high", op: Height(input: "rivers", min: 0.6, max: 1.0, blend: 0.05)),
                ],
                outputs: (height: "rivers", splat: [(layer: 1, mask: "steep"), (layer: 2, mask: "high")], biome: Some("high")),
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn graphs_check_their_wiring() {
        assert!(sample_graph().check().is_ok());
        let bad = r#"(seed: 1, world_size: 10.0, height_range: 1.0, tiles: (1, 1),
            nodes: [(name: "a", op: Blur(input: "b", radius: 1))], outputs: (height: "a"))"#;
        assert!(Graph::parse(bad).unwrap_err().contains("`b`"));
        let graph = sample_graph();
        assert_eq!(Graph::parse(&graph.to_ron()).unwrap(), graph);
    }

    #[test]
    fn a_seed_gives_the_same_tile_every_run() {
        let graph = sample_graph();
        let a = graph.evaluate_tile(1, 0, &Images::new()).unwrap();
        let b = graph.evaluate_tile(1, 0, &Images::new()).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.height.width, VERTEX_RESOLUTION as usize);
        let mut other = graph.clone();
        other.seed = 8;
        assert_ne!(
            other.evaluate_tile(1, 0, &Images::new()).unwrap().height,
            a.height
        );
    }

    #[test]
    fn neighbouring_tiles_agree_on_their_shared_edge_for_point_nodes() {
        // Noise and shapes are point operations: tile (0, 0)'s last column is tile (1, 0)'s
        // first, sample for sample.
        let mut graph = sample_graph();
        graph.outputs.height = "shaped".into();
        let left = graph.evaluate_tile(0, 0, &Images::new()).unwrap().height;
        let right = graph.evaluate_tile(1, 0, &Images::new()).unwrap().height;
        let last = VERTEX_RESOLUTION as usize - 1;
        for z in 0..VERTEX_RESOLUTION as usize {
            assert_eq!(left.get(last, z), right.get(0, z), "row {z}");
        }
    }

    #[test]
    fn the_filters_do_what_they_say() {
        assert_eq!(curve(&[(0.0, 0.0), (0.5, 0.2), (1.0, 1.0)], 0.25), 0.1);
        assert_eq!(band(0.5, 0.4, 0.6, 0.1), 1.0);
        assert!((band(0.35, 0.4, 0.6, 0.1) - 0.5).abs() < 1e-6);
        let flat = Field::new((0, 0), 8, 8, 0.25);
        assert_eq!(blur(&flat, 2), flat);
        assert!(
            slope_degrees(&flat, 1.0, 10.0)
                .data
                .iter()
                .all(|&s| s == 0.0)
        );
    }
}
