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
//! - a layer's points come from its [`Sampler`]: over the ground, Poisson-disk sampling
//!   (Bridson 2007) with the layer's radius, kept half a radius inside each cell's edges so
//!   neighbouring cells never crowd each other; along a spline, every so many metres on it or
//!   either side of it, each piece of the curve (between two control points) on its own, so
//!   moving a point moves only what stands along the pieces it shapes; or within a volume, the
//!   ground's Poisson-disk points inside a box;
//! - a point survives where its layer's conditions (slope, height, biome, splat) hold, with
//!   probability its density, and where the gameplay tags of the areas it falls in match the
//!   layer's `tags` (Phase 54a: the scatter's tagged [`TagArea`]s, which
//!   [`areas_from_scene`] reads from a scene's tagged trigger volumes);
//! - layers are pruned in order: a later layer's point too near an earlier one's is dropped,
//!   and so is any point too near a placed object (the scatter's `obstacles`, which
//!   [`obstacles_from_scene`] reads from a scene's colliders, and any the caller adds);
//! - each point gets a random scale, yaw and tilt.
//!
//! Tree layers are written into the tiles' stored trees, so the runtime sees them as painted
//! trees (and the navmesh as obstacles); prop layers come out as prefab placements; a layer
//! marked `runtime` is left out of both and scattered by the game around streaming sources.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_gameplay::tags::{TagQuery, TagSet};
use serde::{Deserialize, Serialize};

use crate::field::Field;
use crate::noise::uniform;
use crate::spline::Spline;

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

/// Where a layer's points come from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum Sampler {
    /// Poisson-disk points over the ground, cell by cell.
    #[default]
    Surface,
    /// Points along a spline (a `*.spline.ron` beside the scatter file), `spacing` metres
    /// apart along each piece of the curve, on it (`offset` 0) or `offset` metres either side
    /// of it, each moved up to `jitter` metres by its own draw: an avenue, a hedge, a fence.
    Spline {
        spline: String,
        spacing: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default)]
        jitter: f32,
    },
    /// The ground's Poisson-disk points inside a box: `min` and `max` in metres from the
    /// terrain's −X −Z corner, Y above its base, so only where the ground's height is between
    /// the two.
    Volume { min: [f32; 3], max: [f32; 3] },
}

/// A placed object scattering keeps clear of, in metres from the terrain's −X −Z corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObstacleDesc {
    pub at: [f32; 2],
    pub radius: f32,
}

/// The ground an area covers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AreaShape {
    /// A circle of this radius, metres.
    Circle(f32),
    /// A box with these half extents along its own X and Z, turned `yaw` radians around +Y
    /// (as an entity's rotation turns it: its X axis lies along `(cos yaw, −sin yaw)`).
    Box {
        half_extents: [f32; 2],
        #[serde(default)]
        yaw: f32,
    },
}

/// A tagged area of the ground (Phase 54a), in metres from the terrain's −X −Z corner: a
/// layer with `tags` keeps only the points whose areas' tags match them. A village marked
/// `Area.Village` keeps a forest out (`tags: "!Area.Village"`); a marsh marked `Ground.Wet`
/// takes the reeds (`tags: "Ground.Wet"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagArea {
    pub at: [f32; 2],
    pub shape: AreaShape,
    pub tags: TagSet,
}

impl TagArea {
    /// Whether a point is inside the area (its edge included).
    pub fn contains(&self, x: f32, z: f32) -> bool {
        let (dx, dz) = (x - self.at[0], z - self.at[1]);
        match self.shape {
            AreaShape::Circle(radius) => dx * dx + dz * dz <= radius * radius,
            AreaShape::Box { half_extents, yaw } => {
                let (c, s) = (crate::math::cos(yaw), crate::math::sin(yaw));
                let (lx, lz) = (dx * c - dz * s, dx * s + dz * c);
                lx.abs() <= half_extents[0] && lz.abs() <= half_extents[1]
            }
        }
    }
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
    /// Where its points come from: over the ground (the default), along a spline or in a box.
    #[serde(default, skip_serializing_if = "is_surface")]
    pub sampler: Sampler,
    /// A prop layer's props drawn as impostors in the distance (Phase 51g): written onto each
    /// placed prop, over whatever its prefab says. Tree layers take theirs from the tree's
    /// foliage layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<ackee_scene::render_extras::ImpostorDesc>,
    /// Only where the tags of the areas a point falls in match (Phase 54a), written as a tag
    /// query's text: `"Biome.Forest, !Area.Village"`. Ground in no area has no tags, so a
    /// layer that asks for a tag grows only in areas that have it, and one that only excludes
    /// grows everywhere else. Empty (the default), every point.
    #[serde(
        default,
        with = "ackee_gameplay::tags::query_text",
        skip_serializing_if = "TagQuery::is_empty"
    )]
    pub tags: TagQuery,
}

fn is_surface(sampler: &Sampler) -> bool {
    *sampler == Sampler::Surface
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
    /// Placed objects every layer keeps clear of (by the object's radius plus half its own).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obstacles: Vec<ObstacleDesc>,
    /// Tagged areas layers include or exclude by their `tags` (Phase 54a).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<TagArea>,
    /// The splines the layers' samplers follow, by file name, read with [`Scatter::resolve`].
    #[serde(skip)]
    pub splines: BTreeMap<String, Spline>,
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
    /// Metres a normalized height of 1 is.
    fn height_range(&self) -> f32 {
        1.0
    }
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
        for layer in &scatter.layers {
            if let Sampler::Spline { spacing, .. } = &layer.sampler
                && *spacing <= 0.0
            {
                return Err(format!("`{}` needs a spacing along its spline", layer.name));
            }
        }
        Ok(scatter)
    }

    /// Reads the splines its layers' samplers follow, from `dir` (beside the scatter file).
    pub fn resolve(&mut self, dir: &Path) -> Result<(), String> {
        for layer in &self.layers {
            if let Sampler::Spline { spline, .. } = &layer.sampler
                && !self.splines.contains_key(spline)
            {
                let path = dir.join(spline);
                let text = ackee_vfs::read_to_string(&path)
                    .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
                let parsed = Spline::parse(&text).map_err(|e| format!("`{spline}`: {e}"))?;
                self.splines.insert(spline.clone(), parsed);
            }
        }
        Ok(())
    }

    /// A scatter file and the splines its samplers follow.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let mut scatter = Self::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        scatter.resolve(path.parent().unwrap_or(Path::new("")))?;
        Ok(scatter)
    }

    /// A layer's points along its spline, before any condition: each piece of the curve (from
    /// one control point to the next) on its own, `spacing` metres apart starting half a
    /// spacing in, on the curve or `offset` either side of it, moved by up to `jitter`. Empty
    /// for a layer whose spline was not read.
    fn spline_points(&self, index: usize, layer: &ScatterLayer) -> Vec<(f32, f32)> {
        let Sampler::Spline {
            spline,
            spacing,
            offset,
            jitter,
        } = &layer.sampler
        else {
            return Vec::new();
        };
        let Some(curve) = self.splines.get(spline) else {
            return Vec::new();
        };
        let seed = self
            .seed
            .wrapping_add((index as u32).wrapping_mul(0x9E37_79B9));
        let sides: &[f32] = if *offset > 0.0 { &[-1.0, 1.0] } else { &[0.0] };
        let mut out = Vec::new();
        for (piece, line) in curve.pieces().iter().enumerate() {
            let path = crate::spline_mesh::CurvePath::new(line.clone());
            let length = path.length();
            let mut k = 0;
            loop {
                let s = (k as f32 + 0.5) * spacing;
                if s > length {
                    break;
                }
                let frame = path.frame(s);
                for (side, &sign) in sides.iter().enumerate() {
                    let n = (piece as i32).wrapping_mul(7919).wrapping_add(k);
                    let angle = uniform(n, side as i32 * 2, seed) * std::f32::consts::TAU;
                    let reach = uniform(n, side as i32 * 2 + 1, seed) * jitter;
                    out.push((
                        frame.position[0]
                            + frame.right[0] * offset * sign
                            + crate::math::cos(angle) * reach,
                        frame.position[2]
                            + frame.right[2] * offset * sign
                            + crate::math::sin(angle) * reach,
                    ));
                }
                k += 1;
            }
        }
        out
    }

    /// The tags of every area a point is in (none outside them all).
    pub fn area_tags(&self, x: f32, z: f32) -> TagSet {
        let mut tags = TagSet::new();
        for area in self.areas.iter().filter(|a| a.contains(x, z)) {
            for tag in area.tags.iter() {
                tags.add(tag);
            }
        }
        tags
    }

    /// Whether a layer's tag filter lets a point in.
    fn tags_allow(&self, layer: &ScatterLayer, x: f32, z: f32) -> bool {
        layer.tags.is_empty() || layer.tags.matches(&self.area_tags(x, z))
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
        let kept_clear = self
            .obstacles
            .iter()
            .map(|o| (o.at[0], o.at[1], o.radius))
            .chain(obstacles.iter().copied())
            .collect::<Vec<Obstacle>>();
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
            let candidates = match &layer.sampler {
                Sampler::Spline { .. } => self
                    .spline_points(index, layer)
                    .into_iter()
                    .filter(|&(x, z)| x >= cx && x < cx + size && z >= cz && z < cz + size)
                    .collect(),
                Sampler::Surface | Sampler::Volume { .. } => {
                    let inset = r * 0.5;
                    if size <= 2.0 * inset {
                        continue;
                    }
                    let mut points =
                        bridson(&mut draw, (cx + inset, cz + inset), size - 2.0 * inset, r);
                    if let Sampler::Volume { min, max } = &layer.sampler {
                        let range = ground.height_range();
                        points.retain(|&(x, z)| {
                            let y = ground.height(x, z) * range;
                            x >= min[0]
                                && x <= max[0]
                                && z >= min[2]
                                && z <= max[2]
                                && y >= min[1]
                                && y <= max[1]
                        });
                    }
                    points
                }
            };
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
                if keep >= layer.density
                    || !layer.allows(ground, x, z)
                    || !self.tags_allow(layer, x, z)
                {
                    continue;
                }
                let crowded = placed.iter().any(|p| {
                    let other_layer = &self.layers[p.layer];
                    if other_layer.runtime && !layer.runtime {
                        return false;
                    }
                    let other = other_layer.radius;
                    (p.x - x).powi(2) + (p.z - z).powi(2) < ((r + other) * 0.5).powi(2)
                }) || kept_clear.iter().any(|&(ox, oz, or)| {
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

/// The placed objects of a scene a terrain's scatter keeps clear of: every entity with a
/// collider, in metres from the terrain's −X −Z corner. A shape's reach across the ground is
/// its own size (colliders are not scaled by their entity's transform, as in physics); a box
/// much longer than it is wide, such as a wall, becomes a row of circles along its length
/// rather than one circle round all of it. `terrain` names the terrain's manifest as the scene
/// does; `depth` is its size along Z. Entities off the terrain are left out.
pub fn obstacles_from_scene(
    entities: &[ackee_scene::format::EntityDesc],
    terrain: &str,
    depth: f32,
) -> Vec<ObstacleDesc> {
    use ackee_scene::format::ShapeDesc;
    let Some((all, desc, corner)) = on_terrain(entities, terrain, depth) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (transform, entity) in &all {
        let Some(collider) = &entity.collider else {
            continue;
        };
        if collider.sensor {
            continue;
        }
        let at = [
            transform.translation.x - corner.0,
            transform.translation.z - corner.1,
        ];
        if at[0] < 0.0 || at[1] < 0.0 || at[0] > desc.world_size || at[1] > depth {
            continue;
        }
        let (half_x, half_z) = match &collider.shape {
            ShapeDesc::Cuboid { half_extents } => (half_extents[0], half_extents[2]),
            ShapeDesc::RoundCuboid {
                half_extents,
                border_radius,
            } => (
                half_extents[0] + border_radius,
                half_extents[2] + border_radius,
            ),
            ShapeDesc::Ball { radius }
            | ShapeDesc::Capsule { radius, .. }
            | ShapeDesc::Cylinder { radius, .. }
            | ShapeDesc::Cone { radius, .. } => {
                out.push(ObstacleDesc {
                    at,
                    radius: *radius,
                });
                continue;
            }
            _ => {
                out.push(ObstacleDesc { at, radius: 0.5 });
                continue;
            }
        };
        let (half_x, half_z) = (half_x.abs(), half_z.abs());
        let (short, long) = (half_x.min(half_z), half_x.max(half_z));
        if long <= 2.0 * short || short <= 0.0 {
            // Nearly square: one circle through its corners.
            out.push(ObstacleDesc {
                at,
                radius: (half_x * half_x + half_z * half_z).sqrt(),
            });
            continue;
        }
        // Long: circles through the corners of squares `short` across, spaced at most a
        // square apart along the long axis (turned with the entity), so the row covers the box.
        let axis = if half_x >= half_z {
            transform.rotation * ackee_core::math::Vec3::X
        } else {
            transform.rotation * ackee_core::math::Vec3::Z
        };
        let flat = (axis.x * axis.x + axis.z * axis.z).sqrt();
        let (ax, az) = if flat > 1e-6 {
            (axis.x / flat, axis.z / flat)
        } else {
            (1.0, 0.0)
        };
        let count = (long / short).ceil() as u32;
        let span = long - short;
        for i in 0..count {
            let along = -span + 2.0 * span * i as f32 / (count - 1) as f32;
            out.push(ObstacleDesc {
                at: [at[0] + ax * along, at[1] + az * along],
                radius: short * std::f32::consts::SQRT_2,
            });
        }
    }
    out
}

/// Every entity of a scene with its world transform, the terrain section that places
/// `terrain` and the terrain's −X −Z corner in the world; `None` without that terrain.
#[allow(clippy::type_complexity)]
fn on_terrain(
    entities: &[ackee_scene::format::EntityDesc],
    terrain: &str,
    depth: f32,
) -> Option<(
    Vec<(ackee_scene::Transform, ackee_scene::format::EntityDesc)>,
    ackee_scene::format::TerrainDesc,
    (f32, f32),
)> {
    use ackee_scene::format::EntityDesc;
    fn walk(
        entity: &EntityDesc,
        parent: &ackee_scene::Transform,
        out: &mut Vec<(ackee_scene::Transform, EntityDesc)>,
    ) {
        let transform = parent.mul_transform(&entity.transform.to_transform());
        out.push((transform, entity.clone()));
        for child in &entity.children {
            walk(child, &transform, out);
        }
    }
    let mut all = Vec::new();
    for entity in entities {
        walk(entity, &ackee_scene::Transform::default(), &mut all);
    }
    let (placed, desc) = all.iter().find_map(|(t, e)| {
        e.terrain
            .as_ref()
            .filter(|d| d.asset == terrain)
            .map(|d| (*t, d.clone()))
    })?;
    let corner = (
        placed.translation.x - desc.world_size * 0.5,
        placed.translation.z - depth * 0.5,
    );
    Some((all, desc, corner))
}

/// The tagged areas of a scene a terrain's scatter layers filter by (Phase 54a): every entity
/// with gameplay tags and a trigger (sensor) collider, its footprint as a circle (balls,
/// capsules, cylinders, cones) or a turned box, in metres from the terrain's −X −Z corner.
/// `terrain` names the terrain's manifest as the scene does; `depth` is its size along Z.
/// Areas wholly off the terrain are left out. Solid colliders are obstacles instead
/// ([`obstacles_from_scene`]).
pub fn areas_from_scene(
    entities: &[ackee_scene::format::EntityDesc],
    terrain: &str,
    depth: f32,
) -> Vec<TagArea> {
    use ackee_scene::format::ShapeDesc;
    let Some((all, desc, corner)) = on_terrain(entities, terrain, depth) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (transform, entity) in &all {
        let (Some(collider), Some(names)) = (&entity.collider, &entity.tags) else {
            continue;
        };
        let tags = TagSet::of(names.iter().cloned());
        if !collider.sensor || tags.is_empty() {
            continue;
        }
        let at = [
            transform.translation.x - corner.0,
            transform.translation.z - corner.1,
        ];
        let shape = match &collider.shape {
            ShapeDesc::Cuboid { half_extents } => (half_extents[0], half_extents[2], 0.0),
            ShapeDesc::RoundCuboid {
                half_extents,
                border_radius,
            } => (
                half_extents[0] + border_radius,
                half_extents[2] + border_radius,
                0.0,
            ),
            ShapeDesc::Ball { radius }
            | ShapeDesc::Capsule { radius, .. }
            | ShapeDesc::Cylinder { radius, .. }
            | ShapeDesc::Cone { radius, .. } => (0.0, 0.0, radius.abs()),
            _ => continue,
        };
        let (shape, reach) = match shape {
            (_, _, radius) if radius > 0.0 => (AreaShape::Circle(radius), radius),
            (half_x, half_z, _) => {
                let axis = transform.rotation * ackee_core::math::Vec3::X;
                let yaw = libm::atan2f(-axis.z, axis.x);
                let (half_x, half_z) = (half_x.abs(), half_z.abs());
                (
                    AreaShape::Box {
                        half_extents: [half_x, half_z],
                        yaw,
                    },
                    (half_x * half_x + half_z * half_z).sqrt(),
                )
            }
        };
        if at[0] + reach < 0.0
            || at[1] + reach < 0.0
            || at[0] - reach > desc.world_size
            || at[1] - reach > depth
        {
            continue;
        }
        out.push(TagArea { at, shape, tags });
    }
    out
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
    fn placed_objects_listed_in_the_scatter_are_kept_clear_of() {
        let mut scatter = forest();
        let before = scatter.points_in([0.0, 0.0, 96.0, 96.0], &Flat, &[], true);
        assert!(
            before
                .iter()
                .any(|p| (p.x - 48.0).powi(2) + (p.z - 48.0).powi(2) < 100.0)
        );
        scatter.obstacles.push(ObstacleDesc {
            at: [48.0, 48.0],
            radius: 10.0,
        });
        let text = scatter.to_ron();
        assert!(text.contains("obstacles"), "{text}");
        let scatter = Scatter::parse(&text).unwrap();
        let after = scatter.points_in([0.0, 0.0, 96.0, 96.0], &Flat, &[], true);
        for p in &after {
            let r = scatter.layers[p.layer].radius * 0.5 + 10.0;
            assert!(
                (p.x - 48.0).powi(2) + (p.z - 48.0).powi(2) >= r * r,
                "{p:?}"
            );
        }
        // Only the cells the object reaches changed.
        let far = |p: &&Point| (p.x - 48.0).abs() > 50.0 || (p.z - 48.0).abs() > 50.0;
        assert_eq!(
            before.iter().filter(far).collect::<Vec<_>>(),
            after.iter().filter(far).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_spline_sampler_lines_its_curve_and_a_volume_sampler_fills_its_box() {
        use crate::spline::{Spline, SplineMode};
        let avenue = Spline {
            points: vec![
                [10.0, 0.0, 50.0],
                [60.0, 0.0, 50.0],
                [110.0, 0.0, 50.0],
                [160.0, 0.0, 55.0],
                [190.0, 0.0, 60.0],
            ],
            width: 4.0,
            falloff: 2.0,
            mode: SplineMode::Flatten,
            paint: None,
            mesh: None,
            step: 1.0,
        };
        let mut scatter = Scatter::parse(
            r#"(seed: 2, cell: 32.0, layers: [
                (name: "avenue", place: Tree(0), radius: 2.0, sampler: Spline(spline: "avenue.spline.ron", spacing: 8.0, offset: 5.0, jitter: 0.5)),
                (name: "copse", place: Tree(1), radius: 3.0, sampler: Volume(min: (120.0, 0.0, 100.0), max: (180.0, 50.0, 160.0))),
            ])"#,
        )
        .unwrap();
        scatter
            .splines
            .insert("avenue.spline.ron".into(), avenue.clone());
        let area = [0.0, 0.0, 200.0, 200.0];
        let points = scatter.points_in(area, &Flat, &[], true);
        let avenue_points: Vec<&Point> = points.iter().filter(|p| p.layer == 0).collect();
        // Two rows, about every 8 m along 180-odd metres of curve.
        assert!(avenue_points.len() > 35, "{}", avenue_points.len());
        let line = crate::spline_mesh::CurvePath::new(avenue.polyline());
        for p in &avenue_points {
            let nearest = (0..=400)
                .map(|k| line.frame(k as f32 * line.length() / 400.0).position)
                .map(|q| ((q[0] - p.x).powi(2) + (q[2] - p.z).powi(2)).sqrt())
                .fold(f32::MAX, f32::min);
            assert!(
                (nearest - 5.0).abs() < 0.8,
                "{p:?} is {nearest} m off the curve"
            );
        }
        // The copse stays in its box (the flat ground is 0.3 of a 1 m range: inside 0..50).
        let copse: Vec<&Point> = points.iter().filter(|p| p.layer == 1).collect();
        assert!(copse.len() > 20);
        assert!(
            copse
                .iter()
                .all(|p| p.x >= 120.0 && p.x <= 180.0 && p.z >= 100.0 && p.z <= 160.0)
        );

        // Moving the last control point moves only what stands along the pieces it shapes.
        let mut moved = scatter.clone();
        let mut bent = avenue.clone();
        bent.points[4] = [190.0, 0.0, 90.0];
        moved.splines.insert("avenue.spline.ron".into(), bent);
        let after = moved.points_in(area, &Flat, &[], true);
        let first_pieces = |p: &&Point| p.layer == 0 && p.x < 100.0;
        assert_eq!(
            points.iter().filter(first_pieces).collect::<Vec<_>>(),
            after.iter().filter(first_pieces).collect::<Vec<_>>()
        );
        assert_ne!(points, after);
    }

    #[test]
    fn a_scenes_colliders_become_obstacles_on_its_terrain() {
        let scene = ackee_scene::format::SceneFile::parse(
            r#"(entities: [
                (name: Some("Land"), transform: (translation: (100.0, 0.0, 50.0)), terrain: Some((asset: "terrain/land.terrain.ron", world_size: 200.0, height_scale: 50.0))),
                (name: Some("Hut"), transform: (translation: (110.0, 3.0, 60.0)), collider: Some((shape: Cuboid(half_extents: (3.0, 2.0, 4.0))))),
                (name: Some("Far"), transform: (translation: (900.0, 0.0, 0.0)), collider: Some((shape: Ball(radius: 1.0)))),
                (name: Some("Ghost"), transform: (translation: (100.0, 0.0, 50.0)), collider: Some((shape: Ball(radius: 1.0), sensor: true))),
            ])"#,
            std::path::Path::new("level.ron"),
        )
        .unwrap();
        let found = obstacles_from_scene(&scene.entities, "terrain/land.terrain.ron", 100.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].at, [110.0, 60.0]);
        assert!((found[0].radius - 5.0).abs() < 1e-5);
    }

    /// A wall is a row of small circles along its length, turned with it, not one circle as
    /// wide as it is long; its scale (drawing only) does not grow it.
    #[test]
    fn a_long_wall_keeps_clear_only_along_itself() {
        let scene = ackee_scene::format::SceneFile::parse(
            r#"(entities: [
                (name: Some("Land"), transform: (translation: (100.0, 0.0, 100.0)), terrain: Some((asset: "terrain/land.terrain.ron", world_size: 200.0, height_scale: 50.0))),
                (name: Some("Wall"), transform: (translation: (100.0, 1.0, 100.0), rotation: (0.0, 90.0, 0.0), scale: (40.0, 2.0, 1.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 1.0, 0.5))))),
            ])"#,
            std::path::Path::new("level.ron"),
        )
        .unwrap();
        let found = obstacles_from_scene(&scene.entities, "terrain/land.terrain.ron", 200.0);
        assert_eq!(found.len(), 40, "{found:?}");
        let covered = |p: [f32; 2]| {
            found.iter().any(|o| {
                let (dx, dz) = (p[0] - o.at[0], p[1] - o.at[1]);
                dx * dx + dz * dz <= o.radius * o.radius
            })
        };
        // Turned a quarter round, the wall runs along Z through the terrain's middle.
        for k in 0..=40 {
            let z = 80.0 + k as f32;
            assert!(
                covered([100.4, z]) && covered([99.6, z]),
                "a gap in the wall at z {z}"
            );
        }
        assert!(!covered([100.0, 79.0 - 1.0]), "past its end");
        assert!(!covered([102.0, 100.0]), "beside it");
        assert!(found.iter().all(|o| o.radius < 1.0), "{found:?}");
    }

    /// Phase 54a: a layer keeps or drops its points by the tags of the areas they fall in.
    #[test]
    fn a_layer_includes_or_excludes_by_the_tags_of_its_areas() {
        let text = r#"(seed: 9, cell: 32.0,
            layers: [
                (name: "trees", place: Tree(0), radius: 4.0, tags: "!Area.Village"),
                (name: "reeds", place: Prefab("prefabs/reed.prefab.ron"), radius: 1.5, tags: "Ground.Wet, !Area.Village"),
            ],
            areas: [
                (at: (48.0, 48.0), shape: Circle(20.0), tags: ["Area.Village"]),
                (at: (130.0, 40.0), shape: Box(half_extents: (20.0, 10.0)), tags: ["Ground.Wet.Marsh"]),
                (at: (52.0, 52.0), shape: Box(half_extents: (4.0, 4.0), yaw: 0.5), tags: ["Ground.Wet"]),
            ],
        )"#;
        let scatter = Scatter::parse(text).unwrap();
        let area = [0.0, 0.0, 192.0, 96.0];
        let points = scatter.points_in(area, &Flat, &[], true);
        assert_eq!(points, scatter.points_in(area, &Flat, &[], true));
        let in_village = |p: &Point| (p.x - 48.0).powi(2) + (p.z - 48.0).powi(2) <= 400.0;
        let trees: Vec<&Point> = points.iter().filter(|p| p.layer == 0).collect();
        let reeds: Vec<&Point> = points.iter().filter(|p| p.layer == 1).collect();
        assert!(trees.len() > 100, "{}", trees.len());
        assert!(trees.iter().all(|p| !in_village(p)));
        // The reeds grow in the marsh (its tag is under `Ground.Wet`) and nowhere else: not in
        // the small wet patch, which is inside the village.
        assert!(reeds.len() > 20, "{}", reeds.len());
        assert!(
            reeds
                .iter()
                .all(|p| (p.x - 130.0).abs() <= 20.0 && (p.z - 40.0).abs() <= 10.0),
            "{reeds:?}"
        );
        assert_eq!(
            scatter.area_tags(52.0, 52.0),
            TagSet::of(["Area.Village", "Ground.Wet"])
        );
        assert!(scatter.area_tags(10.0, 90.0).is_empty());

        // Outside the village the trees are exactly where a scatter without areas puts them:
        // a dropped point never makes room for another of its own layer.
        let mut plain = scatter.clone();
        plain.areas.clear();
        plain.layers.truncate(1);
        let unfiltered = plain.points_in(area, &Flat, &[], true);
        assert_eq!(
            trees.into_iter().copied().collect::<Vec<_>>(),
            unfiltered
                .into_iter()
                .filter(|p| !in_village(p))
                .collect::<Vec<_>>()
        );

        // The filters and areas are written and read back.
        let again = Scatter::parse(&scatter.to_ron()).unwrap();
        assert_eq!(again, scatter);
        assert!(scatter.to_ron().contains("Ground.Wet, !Area.Village"));
        assert!(Scatter::parse(&text.replace("!Area.Village\"", "!Area..Village\"")).is_err());
    }

    /// Phase 54a: a scene's tagged trigger volumes are the areas; solid or untagged colliders
    /// are not.
    #[test]
    fn a_scenes_tagged_triggers_become_areas_on_its_terrain() {
        let scene = ackee_scene::format::SceneFile::parse(
            r#"(entities: [
                (name: Some("Land"), transform: (translation: (100.0, 0.0, 100.0)), terrain: Some((asset: "terrain/land.terrain.ron", world_size: 200.0, height_scale: 50.0))),
                (name: Some("Village"), tags: Some(["Area.Village"]), transform: (translation: (40.0, 0.0, 60.0)), collider: Some((shape: Ball(radius: 15.0), sensor: true))),
                (name: Some("Road"), tags: Some(["Area.Road"]), transform: (translation: (100.0, 0.0, 100.0), rotation: (0.0, 90.0, 0.0)), collider: Some((shape: Cuboid(half_extents: (40.0, 1.0, 2.0)), sensor: true))),
                (name: Some("Hut"), tags: Some(["Area.Village"]), transform: (translation: (40.0, 0.0, 60.0)), collider: Some((shape: Cuboid(half_extents: (2.0, 2.0, 2.0))))),
                (name: Some("Trigger"), transform: (translation: (40.0, 0.0, 60.0)), collider: Some((shape: Ball(radius: 5.0), sensor: true))),
                (name: Some("Far"), tags: Some(["Area.Far"]), transform: (translation: (900.0, 0.0, 0.0)), collider: Some((shape: Ball(radius: 5.0), sensor: true))),
            ])"#,
            std::path::Path::new("level.ron"),
        )
        .unwrap();
        let areas = areas_from_scene(&scene.entities, "terrain/land.terrain.ron", 200.0);
        assert_eq!(areas.len(), 2, "{areas:?}");
        assert_eq!(areas[0].at, [40.0, 60.0]);
        assert_eq!(areas[0].shape, AreaShape::Circle(15.0));
        assert_eq!(areas[0].tags, TagSet::of(["Area.Village"]));
        // The road, turned a quarter round, runs along Z through the terrain's middle.
        let road = &areas[1];
        for k in -38..=38 {
            assert!(road.contains(100.0, 100.0 + k as f32), "{k}");
        }
        assert!(!road.contains(100.0, 145.0));
        assert!(!road.contains(110.0, 100.0));
        assert!(road.contains(101.5, 100.0));
        // The solid hut is an obstacle, not an area.
        let obstacles = obstacles_from_scene(&scene.entities, "terrain/land.terrain.ron", 200.0);
        assert_eq!(obstacles.len(), 1);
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
