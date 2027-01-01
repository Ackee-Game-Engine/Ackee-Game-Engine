//! Splines (Phase 51c): roads, paths, rivers and ridges.
//!
//! A `*.spline.ron` is a Catmull-Rom curve through control points, in metres from the
//! terrain's −X −Z corner with heights above its base. As a stack layer it shapes the ground
//! along itself, flat across its `width` and fading out over `falloff` on each side:
//!
//! - **Flatten** lays the ground at the curve's height, so a road keeps a level cross-section
//!   over a hill;
//! - **Carve** cuts a rounded channel `depth` below the curve (rivers);
//! - **Raise** heaps a rounded ridge `height` above it.
//!
//! It may paint a splat layer under itself, and a road may lay a mesh along itself
//! ([`Spline::model`]): a cross-section (a crowned road with shoulders, by default) swept along
//! the curve, or a model bent along it and repeated over its length ([`crate::spline_mesh`]).
//! A scene draws it by naming the spline file as its mesh, which the engine builds when the
//! scene loads, cooked or loose ([`load_model`]).
//!
//! [`rivers`] turns the hydrology's flow network, routed over the whole terrain, into river
//! splines, and [`Spline::water`] turns a river spline into the water body Phase 52's water
//! draws along it.

#[cfg(test)]
use ackee_asset::Primitive;
use ackee_asset::{MaterialData, ModelData};
use ackee_core::math::Mat4;
use serde::{Deserialize, Serialize};

use crate::field::Field;

/// What a spline does to the ground.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SplineMode {
    Flatten,
    Carve { depth: f32 },
    Raise { height: f32 },
}

/// A mesh laid along a spline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplineMesh {
    /// How far above the curve the mesh's top is, in metres.
    #[serde(default = "lift")]
    pub lift: f32,
    /// Metres of road one texture repeat covers along its length.
    #[serde(default = "repeat")]
    pub repeat: f32,
    /// Base colour, linear (for a swept cross-section; a model keeps its own materials).
    #[serde(default = "grey")]
    pub color: [f32; 3],
    /// The cross-section swept along the curve: `(across, up)` points in metres, left to
    /// right. Empty for a crowned road as wide as the spline, with shoulders that sink into
    /// the ground either side so its edges never float.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile: Vec<[f32; 2]>,
    /// A glTF model (beside the spline file) bent along the curve instead: its −Z runs along
    /// it, +X to the right, +Y up, one length of it repeated to fill the curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl SplineMesh {
    /// The cross-section swept for a spline `width` wide, `lift` above the curve.
    pub fn cross_section(&self, width: f32) -> Vec<[f32; 2]> {
        if !self.profile.is_empty() {
            return self
                .profile
                .iter()
                .map(|p| [p[0], p[1] + self.lift])
                .collect();
        }
        let half = width * 0.5;
        let shoulder = 0.75;
        let crown = width * 0.015;
        [
            [-half - shoulder, -0.5],
            [-half, 0.0],
            [0.0, crown],
            [half, 0.0],
            [half + shoulder, -0.5],
        ]
        .map(|p| [p[0], p[1] + self.lift])
        .to_vec()
    }
}

fn lift() -> f32 {
    0.05
}
fn repeat() -> f32 {
    8.0
}
fn grey() -> [f32; 3] {
    [0.18, 0.18, 0.19]
}
fn falloff() -> f32 {
    6.0
}
fn step() -> f32 {
    1.0
}

/// A `*.spline.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spline {
    /// Control points: metres from the terrain's −X −Z corner, and metres above its base.
    pub points: Vec<[f32; 3]>,
    /// Width of the flat part, in metres.
    pub width: f32,
    /// Metres beyond each side over which it fades into the ground.
    #[serde(default = "falloff")]
    pub falloff: f32,
    pub mode: SplineMode,
    /// The splat layer painted under it, and how far beyond its width the paint reaches.
    #[serde(default)]
    pub paint: Option<(usize, f32)>,
    #[serde(default)]
    pub mesh: Option<SplineMesh>,
    /// Metres between the curve's samples.
    #[serde(default = "step")]
    pub step: f32,
}

/// Where a terrain's samples are, for the conversion between metres and samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Metres between samples.
    pub spacing: f32,
    /// Metres a normalized height of 1 is.
    pub height_range: f32,
}

/// A spline's effect on one region: the ground it wants and how much, and its paint.
#[derive(Debug, Clone, PartialEq)]
pub struct SplineFields {
    pub height: Field,
    pub weight: Field,
    pub paint: Option<(usize, Field)>,
}

/// One straight piece of the sampled curve.
#[derive(Debug, Clone, Copy)]
struct Segment {
    a: [f32; 3],
    b: [f32; 3],
}

impl Segment {
    /// The nearest point's parameter (0 to 1) and squared distance in the XZ plane.
    fn nearest(&self, x: f32, z: f32) -> (f32, f32) {
        let (dx, dz) = (self.b[0] - self.a[0], self.b[2] - self.a[2]);
        let length = dx * dx + dz * dz;
        let t = if length > 0.0 {
            (((x - self.a[0]) * dx + (z - self.a[2]) * dz) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (px, pz) = (self.a[0] + dx * t, self.a[2] + dz * t);
        (t, (x - px).powi(2) + (z - pz).powi(2))
    }

    fn bounds(&self, reach: f32) -> [f32; 4] {
        [
            self.a[0].min(self.b[0]) - reach,
            self.a[2].min(self.b[2]) - reach,
            self.a[0].max(self.b[0]) + reach,
            self.a[2].max(self.b[2]) + reach,
        ]
    }
}

fn catmull_rom(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32) -> [f32; 3] {
    let (t2, t3) = (t * t, t * t * t);
    std::array::from_fn(|i| {
        0.5 * (2.0 * p1[i]
            + (p2[i] - p0[i]) * t
            + (2.0 * p0[i] - 5.0 * p1[i] + 4.0 * p2[i] - p3[i]) * t2
            + (3.0 * p1[i] - p0[i] - 3.0 * p2[i] + p3[i]) * t3)
    })
}

impl Spline {
    pub fn parse(text: &str) -> Result<Self, String> {
        let spline: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if spline.points.len() < 2 {
            return Err("a spline needs two points or more".into());
        }
        Ok(spline)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a spline serializes")
    }

    /// The curve sampled every `step` metres (or so), through every control point.
    pub fn polyline(&self) -> Vec<[f32; 3]> {
        let p = &self.points;
        let n = p.len();
        let mut out = Vec::new();
        for i in 0..n.saturating_sub(1) {
            let p0 = p[i.saturating_sub(1)];
            let (p1, p2) = (p[i], p[i + 1]);
            let p3 = p[(i + 2).min(n - 1)];
            let length = ((p2[0] - p1[0]).powi(2) + (p2[2] - p1[2]).powi(2)).sqrt();
            let pieces = ((length / self.step.max(0.05)).ceil() as usize).max(1);
            for k in 0..pieces {
                out.push(catmull_rom(p0, p1, p2, p3, k as f32 / pieces as f32));
            }
        }
        if let Some(last) = p.last() {
            out.push(*last);
        }
        out
    }

    /// Each piece of the curve (from one control point to the next) sampled about every
    /// `step` metres, its ends included.
    pub fn pieces(&self) -> Vec<Vec<[f32; 3]>> {
        let p = &self.points;
        let n = p.len();
        (0..n.saturating_sub(1))
            .map(|i| {
                let p0 = p[i.saturating_sub(1)];
                let (p1, p2) = (p[i], p[i + 1]);
                let p3 = p[(i + 2).min(n - 1)];
                let length = ((p2[0] - p1[0]).powi(2) + (p2[2] - p1[2]).powi(2)).sqrt();
                let count = ((length / self.step.max(0.05)).ceil() as usize).max(1);
                (0..=count)
                    .map(|k| catmull_rom(p0, p1, p2, p3, k as f32 / count as f32))
                    .collect()
            })
            .collect()
    }

    fn segments(&self) -> Vec<Segment> {
        self.polyline()
            .windows(2)
            .map(|w| Segment { a: w[0], b: w[1] })
            .collect()
    }

    /// Metres from the curve its effect reaches.
    pub fn reach(&self) -> f32 {
        let paint = self.paint.map_or(0.0, |(_, extra)| extra);
        self.width * 0.5 + self.falloff.max(paint)
    }

    /// The area it affects, in metres: `[min x, min z, max x, max z]`. With `control`, only the
    /// part that control point moves (the four curve pieces it shapes).
    pub fn bounds(&self, control: Option<usize>) -> [f32; 4] {
        let reach = self.reach();
        let n = self.points.len();
        let pieces: Vec<usize> = match control {
            None => (0..n - 1).collect(),
            Some(i) => (i.saturating_sub(2)..(i + 2).min(n - 1)).collect(),
        };
        let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for piece in pieces {
            // Catmull-Rom stays inside its four points' hull.
            for p in &self.points[piece.saturating_sub(1)..=(piece + 2).min(n - 1)] {
                out[0] = out[0].min(p[0] - reach);
                out[1] = out[1].min(p[2] - reach);
                out[2] = out[2].max(p[0] + reach);
                out[3] = out[3].max(p[2] + reach);
            }
        }
        out
    }

    /// The tiles an area overlaps, for a terrain of `tiles` tiles `tile_size` metres across.
    pub fn tiles_in(bounds: [f32; 4], tile_size: f32, tiles: (u32, u32)) -> Vec<(u32, u32)> {
        let cell = |v: f32, count: u32| ((v / tile_size).floor().max(0.0) as u32).min(count - 1);
        if bounds[2] < 0.0 || bounds[3] < 0.0 {
            return Vec::new();
        }
        let (x0, x1) = (cell(bounds[0], tiles.0), cell(bounds[2], tiles.0));
        let (z0, z1) = (cell(bounds[1], tiles.1), cell(bounds[3], tiles.1));
        (z0..=z1)
            .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
            .collect()
    }

    /// Its effect on a region of samples.
    pub fn rasterize(&self, region: &Field, frame: Frame) -> SplineFields {
        let reach = self.reach();
        let s = frame.spacing;
        let area = [
            region.origin.0 as f32 * s,
            region.origin.1 as f32 * s,
            (region.origin.0 + region.width as i64) as f32 * s,
            (region.origin.1 + region.height as i64) as f32 * s,
        ];
        let segments: Vec<Segment> = self
            .segments()
            .into_iter()
            .filter(|seg| {
                let b = seg.bounds(reach);
                b[0] <= area[2] && b[2] >= area[0] && b[1] <= area[3] && b[3] >= area[1]
            })
            .collect();
        let half = self.width * 0.5;
        let fade = |d: f32, extra: f32| {
            if d <= half {
                1.0
            } else {
                let t = ((d - half) / extra.max(1e-3)).clamp(0.0, 1.0);
                1.0 - t * t * (3.0 - 2.0 * t)
            }
        };
        let mode = self.mode;
        let range = frame.height_range;
        let paint_reach = self.paint.map_or(0.0, |(_, extra)| extra);
        let nearest = |x: i64, z: i64| -> Option<(f32, f32)> {
            let (mx, mz) = (x as f32 * s, z as f32 * s);
            let mut best: Option<(f32, f32)> = None;
            for seg in &segments {
                let (t, d2) = seg.nearest(mx, mz);
                if best.is_none_or(|(_, b)| d2 < b) {
                    best = Some((seg.a[1] + (seg.b[1] - seg.a[1]) * t, d2));
                }
            }
            best.map(|(y, d2)| (y, d2.sqrt()))
        };
        let height = Field::from_fn(region.origin, region.width, region.height, |x, z| {
            let Some((y, d)) = nearest(x, z) else {
                return 0.0;
            };
            let across = (d / half.max(1e-3)).min(1.0);
            let metres = match mode {
                SplineMode::Flatten => y,
                SplineMode::Carve { depth } => y - depth * (1.0 - across * across),
                SplineMode::Raise { height } => y + height * (1.0 - across * across),
            };
            metres / range
        });
        let weight = Field::from_fn(region.origin, region.width, region.height, |x, z| {
            nearest(x, z).map_or(0.0, |(_, d)| fade(d, self.falloff))
        });
        let paint = self.paint.map(|(layer, _)| {
            (
                layer,
                Field::from_fn(region.origin, region.width, region.height, |x, z| {
                    nearest(x, z).map_or(0.0, |(_, d)| fade(d, paint_reach))
                }),
            )
        });
        SplineFields {
            height,
            weight,
            paint,
        }
    }

    /// The mesh it lays: its cross-section swept along the curve, `mesh.lift` above it, with
    /// positions relative to `origin` (the terrain's −X −Z corner in its entity's space).
    /// `None` for a spline without a mesh.
    pub fn mesh(&self, origin: [f32; 3]) -> Option<ModelData> {
        self.model(origin, None)
    }

    /// The mesh it lays, bending `model` along the curve when the spline names one (the model
    /// already loaded), its cross-section otherwise.
    pub fn model(&self, origin: [f32; 3], model: Option<&ModelData>) -> Option<ModelData> {
        let style = self.mesh.as_ref()?;
        let path = crate::spline_mesh::CurvePath::new(self.polyline());
        match model.filter(|_| style.model.is_some()) {
            Some(source) => {
                let mut out = source.clone();
                for primitive in &mut out.primitives {
                    let mut mesh = primitive.mesh.clone();
                    // The primitive's own placement in its file, kept, then lifted, then bent.
                    let transform = Mat4::from_cols_array_2d(&primitive.transform);
                    for p in &mut mesh.positions {
                        let placed = transform.transform_point3((*p).into());
                        *p = [placed.x, placed.y + style.lift, placed.z];
                    }
                    for n in &mut mesh.normals {
                        *n = transform
                            .transform_vector3((*n).into())
                            .normalize_or_zero()
                            .to_array();
                    }
                    primitive.mesh = crate::spline_mesh::bend(&path, &mesh, origin);
                    primitive.transform = Mat4::IDENTITY.to_cols_array_2d();
                }
                Some(out)
            }
            None => {
                let mesh = crate::spline_mesh::sweep(
                    &path,
                    &style.cross_section(self.width),
                    style.repeat,
                    origin,
                );
                Some(crate::spline_mesh::single(
                    mesh,
                    MaterialData {
                        base_color_factor: [style.color[0], style.color[1], style.color[2], 1.0],
                        roughness_factor: 0.9,
                        ..Default::default()
                    },
                ))
            }
        }
    }

    /// The water a river spline holds, for Phase 52's water to draw along it: a river body
    /// through the curve, its surface `below` metres under the curve's height (the channel
    /// carved below it holds the rest), as wide as the spline.
    pub fn water(&self, below: f32, flow_speed: f32) -> ackee_water::WaterBody {
        let points = self
            .polyline()
            .into_iter()
            .map(|p| [p[0], p[1] - below, p[2]])
            .collect();
        ackee_water::WaterBody {
            shape: ackee_water::Shape::River {
                points,
                width: self.width,
            },
            level: 0.0,
            depth: match self.mode {
                SplineMode::Carve { depth } => (depth - below).max(0.1),
                _ => 1.0,
            },
            shore: self.falloff,
            flow_speed,
            waves: None,
            ambience: None,
            absorption: [0.45, 0.09, 0.06],
            scattering: [0.02, 0.07, 0.08],
            flow_map: None,
            inflows: Vec::new(),
            dry: None,
        }
    }
}

/// The mesh a spline file lays (its model, if it names one, read from beside it), positions
/// from the terrain's −X −Z corner: what a scene's `mesh: Some(Gltf("road.spline.ron"))`
/// draws.
pub fn load_model(path: &std::path::Path) -> Result<ModelData, String> {
    let text = ackee_vfs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let spline = Spline::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let model = match spline.mesh.as_ref().and_then(|m| m.model.as_ref()) {
        Some(model) => {
            let at = path
                .parent()
                .unwrap_or(std::path::Path::new(""))
                .join(model);
            Some(
                ackee_asset::load_gltf(&at)
                    .map_err(|e| format!("cannot load `{}`: {e}", at.display()))?,
            )
        }
        None => None,
    };
    spline
        .model([0.0; 3], model.as_ref())
        .ok_or_else(|| format!("`{}` lays no mesh", path.display()))
}

/// What [`rivers`] traces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiverSettings {
    /// The flow (0 to 1, as `FlowAccumulation` gives it) a stream needs to be a river.
    pub threshold: f32,
    /// Metres across.
    pub width: f32,
    /// Metres the channel is carved below the stream.
    pub depth: f32,
    /// Rivers shorter than this many metres are left out.
    pub min_length: f32,
}

impl Default for RiverSettings {
    fn default() -> Self {
        Self {
            threshold: 0.85,
            width: 8.0,
            depth: 1.5,
            min_length: 200.0,
        }
    }
}

/// River splines along the flow network: every stream whose flow passes the threshold, traced
/// downhill from where it starts (a wet sample no wet sample drains into) along the drainage the
/// flow was routed by, until it leaves the field or meets a river already traced. `height` and
/// `flow` cover the same samples, `frame.spacing` apart (a coarse flow grid has a coarser
/// spacing). Each river's points are every fourth sample of its path, metres from the
/// terrain's −X −Z corner, at the height of the water's way down (the ground, with any pit it
/// passes filled). Rivers come in the order their sources lie
/// in the field, row by row, so the same field always gives the same rivers.
pub fn rivers(height: &Field, flow: &Field, frame: Frame, settings: RiverSettings) -> Vec<Spline> {
    let drainage = crate::hydrology::Drainage::of(height);
    let w = height.width;
    let n = w * height.height;
    let wet = |i: usize| flow.data[i] >= settings.threshold;
    let downhill = |i: usize| {
        let j = drainage.receiver[i];
        (j != u32::MAX).then_some(j as usize)
    };
    // A source is a wet sample no wet sample drains into.
    let mut fed = vec![false; n];
    for i in (0..n).filter(|&i| wet(i)) {
        if let Some(j) = downhill(i) {
            fed[j] = true;
        }
    }
    let mut traced = vec![false; n];
    let mut out = Vec::new();
    for source in (0..n).filter(|&i| wet(i) && !fed[i]) {
        let mut path = Vec::new();
        let mut at = Some(source);
        while let Some(i) = at {
            let joined = traced[i];
            traced[i] = true;
            let (x, z) = ((i % w) as i64, (i / w) as i64);
            // The filled surface's height: it never rises downstream (a pit is filled to the
            // water that would fill it), so a river's level only ever falls.
            path.push([
                (height.origin.0 + x) as f32 * frame.spacing,
                drainage.filled[i] * frame.height_range,
                (height.origin.1 + z) as f32 * frame.spacing,
            ]);
            if joined {
                break;
            }
            at = downhill(i);
        }
        let length: f32 = path
            .windows(2)
            .map(|p| ((p[1][0] - p[0][0]).powi(2) + (p[1][2] - p[0][2]).powi(2)).sqrt())
            .sum();
        if path.len() >= 2 && length >= settings.min_length {
            // Every fourth sample is enough to steer a Catmull-Rom curve.
            let mut points: Vec<[f32; 3]> = path.iter().step_by(4).copied().collect();
            if points.last() != path.last() {
                points.push(*path.last().expect("not empty"));
            }
            out.push(Spline {
                points,
                width: settings.width,
                falloff: settings.width,
                mode: SplineMode::Carve {
                    depth: settings.depth,
                },
                paint: None,
                mesh: None,
                step: frame.spacing,
            });
        }
    }
    out
}

/// The rivers of a prepared generator graph, traced over the water it routed for `input` (the
/// field a `FlowAccumulation` or `RiverCarve` node reads) across the whole terrain.
pub fn graph_rivers(
    prepared: &crate::Prepared,
    input: &str,
    settings: RiverSettings,
) -> Result<Vec<Spline>, String> {
    let flow = prepared
        .flow(input)
        .ok_or_else(|| format!("no water is routed over `{input}`"))?;
    let graph = prepared.graph();
    let frame = Frame {
        spacing: graph.spacing() * flow.stride as f32,
        height_range: graph.height_range,
    };
    Ok(rivers(&flow.height, &flow.field, frame, settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn road() -> Spline {
        Spline {
            points: vec![[0.0, 10.0, 50.0], [50.0, 30.0, 50.0], [100.0, 10.0, 50.0]],
            width: 8.0,
            falloff: 4.0,
            mode: SplineMode::Flatten,
            paint: Some((2, 1.0)),
            mesh: Some(SplineMesh {
                lift: 0.05,
                repeat: 8.0,
                color: grey(),
                profile: Vec::new(),
                model: None,
            }),
            step: 1.0,
        }
    }

    #[test]
    fn the_curve_passes_through_its_points() {
        let line = road().polyline();
        assert_eq!(line[0], [0.0, 10.0, 50.0]);
        assert!(line.contains(&[50.0, 30.0, 50.0]));
        assert_eq!(*line.last().unwrap(), [100.0, 10.0, 50.0]);
        let back = Spline::parse(&road().to_ron()).unwrap();
        assert_eq!(back, road());
    }

    #[test]
    fn a_road_is_flat_across_and_fades_at_its_sides() {
        let frame = Frame {
            spacing: 1.0,
            height_range: 100.0,
        };
        let region = Field::new((0, 0), 101, 101, 0.0);
        let fields = road().rasterize(&region, frame);
        // On the centre line at x = 50 it is at 30 m; across its width it stays there.
        assert!((fields.height.get(50, 50) * 100.0 - 30.0).abs() < 0.2);
        assert!((fields.height.get(50, 47) - fields.height.get(50, 53)).abs() < 1e-4);
        assert_eq!(fields.weight.get(50, 52), 1.0);
        assert_eq!(fields.weight.get(50, 80), 0.0);
        assert!(fields.weight.get(50, 56) > 0.0 && fields.weight.get(50, 56) < 1.0);
        let paint = fields.paint.unwrap();
        assert_eq!(paint.0, 2);
        assert_eq!(paint.1.get(50, 54), 1.0);
    }

    #[test]
    fn moving_a_point_touches_only_its_part_of_the_curve() {
        let mut long = road();
        long.points = (0..10).map(|i| [i as f32 * 100.0, 0.0, 50.0]).collect();
        let all = long.bounds(None);
        let first = long.bounds(Some(0));
        assert!(first[2] < all[2] / 2.0, "{first:?}");
        assert_eq!(Spline::tiles_in(first, 256.0, (4, 1)), [(0, 0), (1, 0)]);
        assert_eq!(Spline::tiles_in(all, 256.0, (4, 1)).len(), 4);
    }

    #[test]
    fn a_road_lays_a_crowned_mesh_with_shoulders() {
        let road = road();
        let model = road.mesh([0.0; 3]).unwrap();
        let mesh = &model.primitives[0].mesh;
        let rings = road.polyline().len();
        let section = road.mesh.as_ref().unwrap().cross_section(road.width);
        assert_eq!(mesh.positions.len(), rings * section.len());
        assert_eq!(mesh.indices.len(), (rings - 1) * (section.len() - 1) * 6);
        // Over the hill's top at x = 50: the crown is above the curve, the carriageway's edges
        // just above it and the shoulders below it, as wide as the road and more.
        let top = road
            .polyline()
            .iter()
            .position(|p| *p == [50.0, 30.0, 50.0])
            .unwrap();
        let ring = &mesh.positions[top * section.len()..(top + 1) * section.len()];
        assert!(ring[2][1] > 30.05 && ring[1][1] < ring[2][1] && ring[0][1] < 30.0);
        assert!((ring[1][2] - ring[3][2]).abs() > 7.9, "{ring:?}");
    }

    #[test]
    fn a_model_is_bent_along_the_road() {
        // A kerb stone a metre long along −Z, half a metre wide.
        let stone = ModelData {
            primitives: vec![Primitive::new(
                ackee_asset::MeshData {
                    positions: vec![
                        [-0.25, 0.0, 0.0],
                        [0.25, 0.0, 0.0],
                        [-0.25, 0.0, -1.0],
                        [0.25, 0.0, -1.0],
                    ],
                    normals: vec![[0.0, 1.0, 0.0]; 4],
                    uvs: vec![[0.0; 2]; 4],
                    indices: vec![0, 1, 2, 1, 3, 2],
                    ..Default::default()
                },
                None,
                Mat4::IDENTITY.to_cols_array_2d(),
            )],
            ..Default::default()
        };
        let mut road = road();
        road.mesh.as_mut().unwrap().model = Some("stone.glb".into());
        let model = road.model([0.0; 3], Some(&stone)).unwrap();
        let mesh = &model.primitives[0].mesh;
        let length = crate::spline_mesh::CurvePath::new(road.polyline()).length();
        assert_eq!(mesh.positions.len(), 4 * length.round() as usize);
        // It climbs the hill with the curve.
        assert!(mesh.positions.iter().any(|p| p[1] > 29.0));
    }

    #[test]
    fn a_river_holds_water_along_it() {
        let river = Spline {
            mode: SplineMode::Carve { depth: 2.0 },
            ..road()
        };
        let water = river.water(0.5, 1.5);
        let ackee_water::Shape::River { points, width } = &water.shape else {
            panic!("a river");
        };
        assert_eq!(*width, river.width);
        assert_eq!(points.len(), river.polyline().len());
        assert_eq!(points[0][1], 10.0 - 0.5);
        assert!(water.contains(50.0, 50.0) && !water.contains(50.0, 80.0));
    }

    #[test]
    fn rivers_follow_the_drainage_downhill() {
        // A V-shaped valley falling along +Z: one river down its floor.
        let frame = Frame {
            spacing: 4.0,
            height_range: 100.0,
        };
        let height = Field::from_fn((0, 0), 65, 65, |x, z| {
            (x as f32 - 32.0).abs() * 0.01 + (64 - z) as f32 * 0.002
        });
        let flow = crate::hydrology::flow_accumulation(&height);
        let settings = RiverSettings {
            threshold: 0.8,
            min_length: 40.0,
            ..Default::default()
        };
        let found = rivers(&height, &flow, frame, settings);
        assert!(!found.is_empty());
        let longest = found.iter().max_by_key(|river| river.points.len()).unwrap();
        // Down the floor at x = 128 m, falling as it goes.
        for p in &longest.points {
            assert!((p[0] - 128.0).abs() <= 8.0, "{p:?}");
        }
        let (first, last) = (longest.points[0], *longest.points.last().unwrap());
        assert!(last[2] > first[2] && last[1] < first[1]);
        // Its level never rises on the way down.
        for pair in longest.points.windows(2) {
            assert!(pair[1][1] <= pair[0][1], "{pair:?}");
        }
        assert_eq!(found, rivers(&height, &flow, frame, settings));
    }
}
