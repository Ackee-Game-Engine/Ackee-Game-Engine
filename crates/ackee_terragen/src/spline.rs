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
//! ([`Spline::mesh`]), the curve's own cross-section swept along its length.
//!
//! [`rivers`] turns the hydrology's flow network into river splines.

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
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
    /// Base colour, linear.
    #[serde(default = "grey")]
    pub color: [f32; 3],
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
            for k in piece.saturating_sub(1)..=(piece + 2).min(n - 1) {
                let p = self.points[k];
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

    /// The road mesh: the cross-section swept along the curve, `mesh.lift` above it, with
    /// positions relative to `origin` (the terrain's −X −Z corner in its entity's space).
    pub fn mesh(&self, origin: [f32; 3]) -> Option<ModelData> {
        let style = self.mesh.as_ref()?;
        let line = self.polyline();
        let half = self.width * 0.5;
        let mut mesh = MeshData::default();
        let mut along = 0.0;
        for (i, p) in line.iter().enumerate() {
            let prev = line[i.saturating_sub(1)];
            let next = line[(i + 1).min(line.len() - 1)];
            let (dx, dz) = (next[0] - prev[0], next[2] - prev[2]);
            let length = (dx * dx + dz * dz).sqrt().max(1e-6);
            // Right of the direction of travel.
            let (rx, rz) = (-dz / length, dx / length);
            if i > 0 {
                along += ((p[0] - line[i - 1][0]).powi(2) + (p[2] - line[i - 1][2]).powi(2)).sqrt();
            }
            for side in [-1.0f32, 1.0] {
                mesh.positions.push([
                    origin[0] + p[0] + rx * half * side,
                    origin[1] + p[1] + style.lift,
                    origin[2] + p[2] + rz * half * side,
                ]);
                mesh.normals.push([0.0, 1.0, 0.0]);
                mesh.uvs.push([(side + 1.0) * 0.5, along / style.repeat]);
            }
        }
        for i in 0..line.len().saturating_sub(1) as u32 {
            let (l0, r0, l1, r1) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
            // Counter-clockwise from above.
            mesh.indices.extend_from_slice(&[l0, l1, r0, r0, l1, r1]);
        }
        let mut model = ModelData::default();
        model.materials.push(MaterialData {
            base_color_factor: [style.color[0], style.color[1], style.color[2], 1.0],
            roughness_factor: 0.9,
            ..Default::default()
        });
        model.primitives.push(Primitive::new(
            mesh,
            Some(0),
            Mat4::IDENTITY.to_cols_array_2d(),
        ));
        Some(model)
    }
}

/// River splines along the flow network: every stream whose flow passes `threshold`, traced
/// downhill from where it starts until it leaves the field or meets a river already traced.
/// `height` and `flow` are fields over the same samples (flow from
/// [`crate::hydrology::flow_accumulation`]); rivers shorter than `min_points` samples are
/// dropped.
pub fn rivers(
    height: &Field,
    flow: &Field,
    threshold: f32,
    frame: Frame,
    width: f32,
    depth: f32,
    min_points: usize,
) -> Vec<Spline> {
    let filled = crate::hydrology::fill_pits(height);
    let (w, h) = (height.width as i64, height.height as i64);
    let wet = |x: i64, z: i64| flow.get(x as usize, z as usize) >= threshold;
    let downhill = |x: i64, z: i64| -> Option<(i64, i64)> {
        let here = filled.get(x as usize, z as usize);
        let mut best = None;
        let mut steepest = 0.0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (nx, nz) = (x + dx, z + dz);
                if (dx, dz) == (0, 0) || nx < 0 || nz < 0 || nx >= w || nz >= h {
                    continue;
                }
                let drop = (here - filled.get(nx as usize, nz as usize))
                    / ((dx * dx + dz * dz) as f32).sqrt();
                if drop > steepest {
                    steepest = drop;
                    best = Some((nx, nz));
                }
            }
        }
        best
    };
    // A source is a wet sample no wet sample drains into.
    let mut fed = vec![false; (w * h) as usize];
    for z in 0..h {
        for x in 0..w {
            if wet(x, z)
                && let Some((nx, nz)) = downhill(x, z)
            {
                fed[(nz * w + nx) as usize] = true;
            }
        }
    }
    let mut traced = vec![false; (w * h) as usize];
    let mut out = Vec::new();
    for z in 0..h {
        for x in 0..w {
            if !wet(x, z) || fed[(z * w + x) as usize] {
                continue;
            }
            let mut path = Vec::new();
            let mut at = Some((x, z));
            while let Some((px, pz)) = at {
                let index = (pz * w + px) as usize;
                let joined = traced[index];
                traced[index] = true;
                let gx = (height.origin.0 + px) as f32 * frame.spacing;
                let gz = (height.origin.1 + pz) as f32 * frame.spacing;
                path.push([
                    gx,
                    height.get(px as usize, pz as usize) * frame.height_range,
                    gz,
                ]);
                if joined {
                    break;
                }
                at = downhill(px, pz);
            }
            if path.len() >= min_points {
                // Every fourth sample is enough to steer a Catmull-Rom curve.
                let mut points: Vec<[f32; 3]> = path.iter().step_by(4).copied().collect();
                if points.last() != path.last() {
                    points.push(*path.last().expect("not empty"));
                }
                out.push(Spline {
                    points,
                    width,
                    falloff: width,
                    mode: SplineMode::Carve { depth },
                    paint: None,
                    mesh: None,
                    step: frame.spacing,
                });
            }
        }
    }
    out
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
    fn a_road_lays_a_mesh() {
        let model = road().mesh([0.0; 3]).unwrap();
        let mesh = &model.primitives[0].mesh;
        assert_eq!(mesh.positions.len(), road().polyline().len() * 2);
        assert_eq!(mesh.indices.len(), (road().polyline().len() - 1) * 6);
    }
}
