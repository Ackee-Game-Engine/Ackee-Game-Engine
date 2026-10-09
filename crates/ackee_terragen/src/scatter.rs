//! Biomes and scattering (Phase 51e).
//!
//! **Biomes.** A [`BiomeTable`] picks a biome at each sample from its altitude, moisture
//! (from the flow) and temperature (cooling with altitude), first match wins. The map is
//! stored beside the manifest as `<name>.biome.png`, one 8-bit sample every
//! [`BIOME_STEP`] height samples, for rules, scatter and gameplay (`terrain_biome_at`).
//!
//! **Scattering.** A `*.scatter.ron` places trees, rocks and props over the ground:
//!
//! - the terrain is cut into square cells, each scattered from a seed made of the cell's
//!   coordinates, so editing one area never moves anything in another;
//! - within a cell, Poisson-disk sampling (Bridson 2007) with each layer's radius, kept half a
//!   radius inside the cell's edges so neighbouring cells never crowd each other;
//! - a point survives where its layer's conditions (slope, height, biome, splat) hold, with
//!   probability its density;
//! - layers are pruned in order: a later layer's point too near an earlier one's (or a placed
//!   object) is dropped;
//! - each point gets a random scale, yaw and tilt.
//!
//! Tree layers are written into the tiles' stored trees, so the runtime sees them as painted
//! trees (and the navmesh as obstacles); prop layers come out as prefab placements; a layer
//! marked `runtime` is left out of both and scattered by the game around streaming sources.

use serde::{Deserialize, Serialize};

use crate::field::Field;
use crate::noise::uniform;

/// Height samples for each biome map sample.
pub const BIOME_STEP: u32 = 4;

/// One biome's ranges; a sample in all of them is in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Biome {
    pub name: String,
    /// Normalized height.
    #[serde(default = "full")]
    pub altitude: (f32, f32),
    /// 0 (dry) to 1 (in a river).
    #[serde(default = "full")]
    pub moisture: (f32, f32),
    /// 0 (cold) to 1 (warm).
    #[serde(default = "full")]
    pub temperature: (f32, f32),
}

fn full() -> (f32, f32) {
    (f32::MIN, f32::MAX)
}

/// Biomes in order of preference.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BiomeTable {
    pub biomes: Vec<Biome>,
    /// How much temperature falls from the bottom of the range to the top.
    #[serde(default = "lapse")]
    pub lapse: f32,
}

fn lapse() -> f32 {
    0.8
}

impl BiomeTable {
    /// The biome index at each sample (as floats), the last biome where none matches.
    pub fn classify(&self, height: &Field, moisture: &Field) -> Field {
        let last = self.biomes.len().saturating_sub(1) as f32;
        height.zip(moisture, |h, m| {
            let t = 1.0 - h * self.lapse;
            let inside = |(lo, hi): (f32, f32), v: f32| v >= lo && v <= hi;
            self.biomes
                .iter()
                .position(|b| {
                    inside(b.altitude, h) && inside(b.moisture, m) && inside(b.temperature, t)
                })
                .map_or(last, |i| i as f32)
        })
    }
}

fn one() -> f32 {
    1.0
}
fn scale() -> (f32, f32) {
    (0.8, 1.2)
}

/// What a layer places.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Place {
    /// A tree: an index into the terrain manifest's `trees`.
    Tree(u8),
    /// A prefab, by its path under the asset root.
    Prefab(String),
}

/// One scatter layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScatterLayer {
    pub name: String,
    pub place: Place,
    /// No two of this layer's points are closer, in metres.
    pub radius: f32,
    /// The chance a point that passes the conditions is kept.
    #[serde(default = "one")]
    pub density: f32,
    /// Degrees.
    #[serde(default)]
    pub slope: Option<(f32, f32)>,
    /// Normalized height.
    #[serde(default)]
    pub height: Option<(f32, f32)>,
    /// Only in these biomes.
    #[serde(default)]
    pub biomes: Vec<u8>,
    /// Only where this splat layer weighs at least half.
    #[serde(default)]
    pub splat: Option<usize>,
    #[serde(default = "scale")]
    pub scale: (f32, f32),
    /// Most tilt from upright, degrees (props only; trees stand up).
    #[serde(default)]
    pub tilt: f32,
    /// Grown by the game around streaming sources instead of written.
    #[serde(default)]
    pub runtime: bool,
}

fn cell() -> f32 {
    64.0
}

/// A `*.scatter.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scatter {
    pub seed: u32,
    /// Metres along each side of a cell.
    #[serde(default = "cell")]
    pub cell: f32,
    pub layers: Vec<ScatterLayer>,
}

/// A placed point, in metres from the terrain's −X −Z corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub layer: usize,
    pub x: f32,
    pub z: f32,
    /// Radians around +Y.
    pub yaw: f32,
    pub scale: f32,
    /// Radians from upright, and the direction it leans (radians around +Y).
    pub tilt: (f32, f32),
}

/// What the scatter sees of the ground at a point.
pub trait GroundSample {
    /// Normalized height.
    fn height(&self, x: f32, z: f32) -> f32;
    /// Degrees.
    fn slope(&self, x: f32, z: f32) -> f32;
    fn biome(&self, _x: f32, _z: f32) -> Option<u8> {
        None
    }
    /// A splat layer's weight, 0 to 1.
    fn splat(&self, _layer: usize, _x: f32, _z: f32) -> f32 {
        1.0
    }
}

/// An object already in the scene that scattering keeps clear of: centre and radius, metres.
pub type Obstacle = (f32, f32, f32);

/// A small seeded random stream (SplitMix-style over the noise hash).
struct Draw {
    cell: (i32, i32),
    seed: u32,
    n: u32,
}

impl Draw {
    fn next(&mut self) -> f32 {
        self.n += 1;
        uniform(
            self.cell.0.wrapping_mul(7919).wrapping_add(self.n as i32),
            self.cell.1,
            self.seed,
        )
    }
}

impl Scatter {
    pub fn parse(text: &str) -> Result<Self, String> {
        let scatter: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if scatter.cell <= 0.0 || scatter.layers.iter().any(|l| l.radius <= 0.0) {
            return Err("a scatter needs a cell size and every layer a radius".into());
        }
        Ok(scatter)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a scatter serializes")
    }

    /// Every layer's points in one cell. Depends only on the scatter, the cell and the ground
    /// and obstacles inside it.
    ///
    /// Runtime layers are pruned against the stored layers before them, but a stored layer
    /// never against a runtime one, so the stored points are the same whether or not the
    /// runtime layers are made (`runtime: false` leaves them out, as writing tiles does).
    pub fn cell_points(
        &self,
        cell: (i32, i32),
        ground: &dyn GroundSample,
        obstacles: &[Obstacle],
        runtime: bool,
    ) -> Vec<Point> {
        let size = self.cell;
        let (cx, cz) = (cell.0 as f32 * size, cell.1 as f32 * size);
        let mut placed: Vec<Point> = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            if layer.runtime && !runtime {
                continue;
            }
            let mut draw = Draw {
                cell,
                seed: self
                    .seed
                    .wrapping_add((index as u32).wrapping_mul(0x9E37_79B9)),
                n: 0,
            };
            let r = layer.radius;
            let inset = r * 0.5;
            if size <= 2.0 * inset {
                continue;
            }
            let candidates = bridson(&mut draw, (cx + inset, cz + inset), size - 2.0 * inset, r);
            for (x, z) in candidates {
                // Every draw is made whatever the outcome, so one point's fate never shifts
                // another's.
                let (keep, yaw, scale, tilt, lean) = (
                    draw.next(),
                    draw.next(),
                    draw.next(),
                    draw.next(),
                    draw.next(),
                );
                if keep >= layer.density || !layer.allows(ground, x, z) {
                    continue;
                }
                let crowded = placed.iter().any(|p| {
                    let other_layer = &self.layers[p.layer];
                    if other_layer.runtime && !layer.runtime {
                        return false;
                    }
                    let other = other_layer.radius;
                    (p.x - x).powi(2) + (p.z - z).powi(2) < ((r + other) * 0.5).powi(2)
                }) || obstacles.iter().any(|&(ox, oz, or)| {
                    (ox - x).powi(2) + (oz - z).powi(2) < (or + r * 0.5).powi(2)
                });
                if crowded {
                    continue;
                }
                placed.push(Point {
                    layer: index,
                    x,
                    z,
                    yaw: yaw * std::f32::consts::TAU,
                    scale: layer.scale.0 + (layer.scale.1 - layer.scale.0) * scale,
                    tilt: (layer.tilt.to_radians() * tilt, lean * std::f32::consts::TAU),
                });
            }
        }
        placed
    }

    /// The cells covering an area, in metres `[min x, min z, max x, max z]`.
    pub fn cells_in(&self, area: [f32; 4]) -> Vec<(i32, i32)> {
        let c = |v: f32| (v / self.cell).floor() as i32;
        let (x0, z0, x1, z1) = (c(area[0]), c(area[1]), c(area[2] - 1e-3), c(area[3] - 1e-3));
        (z0..=z1)
            .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
            .collect()
    }

    /// Every point over an area, cell by cell (in parallel; the result is in cell order).
    pub fn points_in(
        &self,
        area: [f32; 4],
        ground: &(dyn GroundSample + Sync),
        obstacles: &[Obstacle],
        runtime: bool,
    ) -> Vec<Point> {
        use rayon::prelude::*;
        let cells = self.cells_in(area);
        ackee_core::tasks::install(|| {
            cells
                .par_iter()
                .map(|&cell| self.cell_points(cell, ground, obstacles, runtime))
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .filter(|p| p.x >= area[0] && p.x < area[2] && p.z >= area[1] && p.z < area[3])
        .collect()
    }
}

impl ScatterLayer {
    fn allows(&self, ground: &dyn GroundSample, x: f32, z: f32) -> bool {
        let inside = |(lo, hi): (f32, f32), v: f32| v >= lo && v <= hi;
        if let Some(range) = self.slope
            && !inside(range, ground.slope(x, z))
        {
            return false;
        }
        if let Some(range) = self.height
            && !inside(range, ground.height(x, z))
        {
            return false;
        }
        if !self.biomes.is_empty() && !ground.biome(x, z).is_some_and(|b| self.biomes.contains(&b))
        {
            return false;
        }
        if let Some(splat) = self.splat
            && ground.splat(splat, x, z) < 0.5
        {
            return false;
        }
        true
    }
}

/// Bridson's Poisson-disk sampling over a square from `corner`, `size` metres across, no two
/// points closer than `r`.
fn bridson(draw: &mut Draw, corner: (f32, f32), size: f32, r: f32) -> Vec<(f32, f32)> {
    const TRIES: u32 = 30;
    let grid_cell = r / std::f32::consts::SQRT_2;
    let n = (size / grid_cell).ceil() as usize + 1;
    let mut grid: Vec<Option<usize>> = vec![None; n * n];
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut active = Vec::new();
    let slot = |p: (f32, f32)| {
        (
            ((p.0 - corner.0) / grid_cell) as usize,
            ((p.1 - corner.1) / grid_cell) as usize,
        )
    };
    let first = (corner.0 + draw.next() * size, corner.1 + draw.next() * size);
    let (gx, gz) = slot(first);
    grid[gz * n + gx] = Some(0);
    points.push(first);
    active.push(0);
    while !active.is_empty() {
        let pick = ((draw.next() * active.len() as f32) as usize).min(active.len() - 1);
        let centre = points[active[pick]];
        let mut found = false;
        for _ in 0..TRIES {
            let angle = draw.next() * std::f32::consts::TAU;
            let distance = r * (1.0 + draw.next());
            let p = (
                centre.0 + distance * crate::math::cos(angle),
                centre.1 + distance * crate::math::sin(angle),
            );
            if p.0 < corner.0 || p.1 < corner.1 || p.0 >= corner.0 + size || p.1 >= corner.1 + size
            {
                continue;
            }
            let (gx, gz) = slot(p);
            let clear = (gz.saturating_sub(2)..(gz + 3).min(n)).all(|z| {
                (gx.saturating_sub(2)..(gx + 3).min(n)).all(|x| {
                    grid[z * n + x].is_none_or(|i| {
                        (points[i].0 - p.0).powi(2) + (points[i].1 - p.1).powi(2) >= r * r
                    })
                })
            });
            if clear {
                grid[gz * n + gx] = Some(points.len());
                active.push(points.len());
                points.push(p);
                found = true;
                break;
            }
        }
        if !found {
            active.swap_remove(pick);
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Flat;
    impl GroundSample for Flat {
        fn height(&self, _: f32, _: f32) -> f32 {
            0.3
        }
        fn slope(&self, x: f32, _: f32) -> f32 {
            // Steep east of x = 100.
            if x > 100.0 { 60.0 } else { 5.0 }
        }
    }

    fn forest() -> Scatter {
        Scatter::parse(
            r#"(seed: 4, cell: 32.0, layers: [
                (name: "pines", place: Tree(0), radius: 4.0, slope: Some((0.0, 35.0))),
                (name: "rocks", place: Prefab("prefabs/rock.prefab.ron"), radius: 2.0, density: 0.5, tilt: 10.0),
            ])"#,
        )
        .unwrap()
    }

    #[test]
    fn points_keep_their_distance_across_cells_and_layers() {
        let points = forest().points_in([0.0, 0.0, 96.0, 96.0], &Flat, &[], true);
        assert!(points.iter().filter(|p| p.layer == 0).count() > 100);
        for (i, a) in points.iter().enumerate() {
            for b in &points[i + 1..] {
                let r = (forest().layers[a.layer].radius + forest().layers[b.layer].radius) * 0.5;
                let d = ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt();
                assert!(d >= r - 1e-3, "{a:?} and {b:?} are {d} apart");
            }
        }
    }

    #[test]
    fn a_scatter_is_the_same_every_run_and_conditions_hold() {
        let a = forest().points_in([0.0, 0.0, 160.0, 64.0], &Flat, &[], true);
        let b = forest().points_in([0.0, 0.0, 160.0, 64.0], &Flat, &[], true);
        assert_eq!(a, b);
        assert!(a.iter().filter(|p| p.layer == 0).all(|p| p.x <= 100.0));
        assert!(a.iter().any(|p| p.layer == 1 && p.x > 100.0));
    }

    #[test]
    fn editing_one_cell_leaves_its_neighbours_alone() {
        let scatter = forest();
        let before = scatter.points_in([0.0, 0.0, 96.0, 96.0], &Flat, &[], true);
        // A placed object in the middle cell.
        let after = scatter.points_in([0.0, 0.0, 96.0, 96.0], &Flat, &[(48.0, 48.0, 10.0)], true);
        let outside = |p: &&Point| !(32.0..64.0).contains(&p.x) || !(32.0..64.0).contains(&p.z);
        assert_eq!(
            before.iter().filter(outside).collect::<Vec<_>>(),
            after.iter().filter(outside).collect::<Vec<_>>()
        );
        assert_ne!(before, after);
    }

    #[test]
    fn biomes_follow_altitude_and_moisture() {
        let table: BiomeTable = ron::from_str(
            r#"(biomes: [
                (name: "river", moisture: (0.7, 1.0)),
                (name: "snow", temperature: (0.0, 0.4)),
                (name: "forest", altitude: (0.0, 0.6)),
                (name: "moor"),
            ])"#,
        )
        .unwrap();
        let height = Field::from_fn((0, 0), 4, 1, |x, _| [0.2, 0.2, 0.7, 0.9][x as usize]);
        let moisture = Field::from_fn((0, 0), 4, 1, |x, _| [0.0, 0.9, 0.0, 0.0][x as usize]);
        assert_eq!(
            table.classify(&height, &moisture).data,
            [2.0, 0.0, 3.0, 1.0]
        );
    }
}
