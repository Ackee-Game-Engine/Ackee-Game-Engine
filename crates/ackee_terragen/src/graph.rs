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
//! **Evaluation** is in [`crate::eval`]: the whole terrain at once when it is small enough, or
//! a region at a time with exactly the margin its neighbourhood nodes reach, which gives the
//! same bits. Hydrology always runs over the whole terrain.

use std::collections::HashMap;

use ackee_terrain::CELL_RESOLUTION;
use serde::{Deserialize, Serialize};

use crate::erosion::Hydraulic;
use crate::field::Field;
use crate::math as m;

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
        /// Drops for every 256 × 256 samples.
        droplets: u32,
        #[serde(default = "lifetime")]
        lifetime: u32,
        /// The drops run in this many rounds, each over the ground the last left.
        #[serde(default = "rounds")]
        rounds: u32,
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
fn rounds() -> u32 {
    2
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
    /// How much water gathers (a `FlowAccumulation` node), for the stack's rules and rivers.
    pub flow: Option<String>,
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
    pub flow: Option<Field>,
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
    pub(crate) fn inputs(op: &Op) -> Vec<&str> {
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

    /// The names a node reads, to change (a rename follows them).
    pub fn inputs_mut(op: &mut Op) -> Vec<&mut String> {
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

    /// The names of the nodes a node reads (for a tool listing its wires).
    pub fn node_inputs(op: &Op) -> Vec<&str> {
        Self::inputs(op)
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
            .chain(&self.outputs.biome)
            .chain(&self.outputs.flow);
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
    pub(crate) fn samples_x(&self) -> f32 {
        (self.tiles.0 * CELL_RESOLUTION) as f32
    }

    /// Metres between samples.
    pub fn spacing(&self) -> f32 {
        self.world_size / self.samples_x()
    }

    /// One tile's fields. This prepares the whole graph first (its hydrology runs over the
    /// whole terrain), so to evaluate many tiles, [`Graph::prepare`] once and ask the result.
    pub fn evaluate_tile(&self, x: u32, z: u32, images: &Images) -> Result<TileFields, String> {
        self.prepare(images)?.tile(x, z)
    }
}

/// 1 inside `lo..=hi`, fading to 0 over `blend` outside it.
pub(crate) fn band(v: f32, lo: f32, hi: f32, blend: f32) -> f32 {
    if v < lo {
        (1.0 - (lo - v) / blend).max(0.0)
    } else if v > hi {
        (1.0 - (v - hi) / blend).max(0.0)
    } else {
        1.0
    }
}

pub(crate) fn curve(points: &[(f32, f32)], v: f32) -> f32 {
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
pub(crate) fn blur(field: &Field, radius: usize) -> Field {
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
    use ackee_terrain::VERTEX_RESOLUTION;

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
    fn neighbouring_tiles_agree_on_their_shared_edge() {
        // Every node, erosion and rivers too: tile (0, 0)'s last column is tile (1, 0)'s
        // first, sample for sample.
        let graph = sample_graph();
        let prepared = graph
            .prepare_with(std::sync::Arc::new(Images::new()), crate::eval::Mode::Tiled)
            .unwrap();
        let left = prepared.tile(0, 0).unwrap().height;
        let right = prepared.tile(1, 0).unwrap().height;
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
