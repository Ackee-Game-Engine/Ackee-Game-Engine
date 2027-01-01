//! Water bodies (Phase 52a): an ocean, a lake, a river or a custom footprint, with its level,
//! waves, flow and how it carves the ground.
//!
//! Positions are in the body entity's space (its translation taken off): XZ in metres, Y up.
//! A `*.water.ron` file holds one [`WaterBody`].

use serde::{Deserialize, Serialize};

use crate::basin::{BedGrid, DryMask, Shared};
use crate::waves::{WaveSettings, Waves};

/// The shape of a body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    /// Everywhere, out to the horizon.
    Ocean,
    /// A closed outline at the body's level (the last point joins the first).
    Lake { shore: Vec<[f32; 2]> },
    /// A spline through points whose Y is the water level there, `width` across.
    River { points: Vec<[f32; 3]>, width: f32 },
    /// A rectangle from `min` to `max` at the body's level: pools and canals.
    Custom { min: [f32; 2], max: [f32; 2] },
    /// Wherever this ground is below the body's level (ABI 1.61): what filling ground makes.
    Basin(Shared<BedGrid>),
}

/// Water pouring into a body (ABI 1.61): a pipe, a weir, a breach. It falls from `point` to the
/// surface, foams where it lands and runs on from there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inflow {
    /// In the body's space.
    pub point: [f32; 3],
    /// Which way it comes out, of length 1.
    pub direction: [f32; 3],
    /// How fast, in m/s.
    pub speed: f32,
    /// How wide, in metres.
    pub width: f32,
}

const GRAVITY: f32 = 9.81;

impl Inflow {
    /// Seconds it falls for before it meets water at `level`, none when it comes out under it.
    pub fn fall(&self, level: f32) -> f32 {
        let (up, drop) = (self.direction[1] * self.speed, self.point[1] - level);
        if drop <= 0.0 {
            return 0.0;
        }
        (up + libm::sqrtf(up * up + 2.0 * GRAVITY * drop)) / GRAVITY
    }

    /// Where it is `t` seconds after it came out.
    pub fn at(&self, t: f32) -> [f32; 3] {
        std::array::from_fn(|a| {
            let straight = self.point[a] + self.direction[a] * self.speed * t;
            if a == 1 {
                straight - 0.5 * GRAVITY * t * t
            } else {
                straight
            }
        })
    }

    /// Which way it heads over the ground, none when it falls straight down.
    pub fn heading(&self) -> Option<[f32; 2]> {
        let [x, _, z] = self.direction;
        let length = libm::sqrtf(x * x + z * z);
        (length > 0.05).then(|| [x / length, z / length])
    }

    /// How far its current carries, in metres.
    pub fn reach(&self) -> f32 {
        self.width * 3.0 + self.speed * 4.0
    }

    /// The current it makes at a point of water at `level`, and how white the water is there,
    /// 0 to 1.
    fn effect(&self, x: f32, z: f32, level: f32) -> ([f32; 2], f32) {
        let t = self.fall(level);
        let [cx, _, cz] = self.at(t);
        let (dx, dz) = (x - cx, z - cz);
        let (reach, half) = (self.reach(), (self.width * 0.5).max(0.25));
        let away = libm::sqrtf(dx * dx + dz * dz);
        if away > reach + half {
            return ([0.0; 2], 0.0);
        }
        let smooth = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            v * v * (3.0 - 2.0 * v)
        };
        let churn = half * 1.4 + GRAVITY * t * 0.12;
        match self.heading() {
            Some([hx, hz]) => {
                let (along, across) = (dx * hx + dz * hz, (dx * hz - dz * hx).abs());
                // A jet: widening and slowing as it goes, with no more than a lip behind.
                let wide = half + along.max(0.0) * 0.2;
                let on = smooth(1.0 - along / reach)
                    * smooth(1.0 + along / half)
                    * smooth((wide * 1.5 - across) / (wide * 0.75));
                let flow = self.speed * on;
                let white = on * smooth(1.0 - along / (churn * 4.0));
                let landing = smooth(1.5 - away / churn);
                ([hx * flow, hz * flow], white.max(landing))
            }
            None => {
                let on = smooth(1.0 - away / reach);
                let flow = (self.speed * 0.3).min(2.0) * on * smooth(away / half);
                let out = away.max(1e-3);
                (
                    [dx / out * flow, dz / out * flow],
                    smooth(1.5 - away / churn),
                )
            }
        }
    }
}

fn one() -> f32 {
    1.0
}
fn deep() -> f32 {
    4.0
}
fn shore() -> f32 {
    12.0
}
fn absorption() -> [f32; 3] {
    [0.45, 0.09, 0.06]
}
fn scattering() -> [f32; 3] {
    [0.02, 0.07, 0.08]
}

/// A body of water.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaterBody {
    pub shape: Shape,
    /// The rest level of an ocean, lake or custom body, in metres.
    #[serde(default)]
    pub level: f32,
    /// How deep it carves the ground below its level, in metres.
    #[serde(default = "deep")]
    pub depth: f32,
    /// Metres over which the carved bed rises to the shore, and the bank beyond it to the
    /// ground.
    #[serde(default = "shore")]
    pub shore: f32,
    /// A river's flow at its centre, m/s.
    #[serde(default = "one")]
    pub flow_speed: f32,
    /// The waves on it; none for still water.
    #[serde(default)]
    pub waves: Option<WaveSettings>,
    /// A loop played on the ambience bus while the listener is near (Phase 52g): surf for a
    /// shore, a babble for a river. Relative to the asset root. Louder as the waves rise or
    /// the river runs faster.
    #[serde(default)]
    pub ambience: Option<String>,
    /// Per-metre absorption and scattering of red, green and blue light (Beer–Lambert), for
    /// the renderer.
    #[serde(default = "absorption")]
    pub absorption: [f32; 3],
    #[serde(default = "scattering")]
    pub scattering: [f32; 3],
    /// Flow painted over the body (Phase 52b): corrections to a river's flow along its spline,
    /// or currents in still water. Gameplay's flow and what the surface carries both read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_map: Option<FlowMap>,
    /// Water pouring into it (ABI 1.61).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inflows: Vec<Inflow>,
    /// Ground an ocean stays off (ABI 1.61), set while the game runs.
    #[serde(skip)]
    pub dry: Option<Shared<DryMask>>,
}

/// Flow an artist painted over a body (Phase 52b): cells of a grid in the body's space, each
/// the flow painted there and how much of the spline's flow it replaces. Between cell centres
/// the painting blends bilinearly, so a stroke has soft edges. Only painted cells are stored, so
/// the map lives in the body's file and is cooked with it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowMap {
    /// Metres a cell spans: cell `(i, j)` covers `i·cell..(i + 1)·cell` in X and the same in Z.
    pub cell: f32,
    /// The painted cells, in rows of Z then X.
    #[serde(default)]
    pub cells: Vec<FlowCell>,
}

/// One painted cell of a [`FlowMap`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowCell {
    /// The cell, `[i, j]` along X and Z.
    pub at: [i32; 2],
    /// The painted flow, m/s in XZ.
    pub flow: [f32; 2],
    /// 0 (the spline's flow) to 1 (the painted flow alone).
    pub weight: f32,
}

/// Optical depth at which a twentieth of the light is left.
const CLEAR: f32 = 3.0;

/// Painted weight under which a cell is let go.
const FORGOTTEN: f32 = 0.01;

impl FlowMap {
    /// A map of `cell`-metre cells with nothing painted.
    pub fn new(cell: f32) -> Self {
        Self {
            cell,
            cells: Vec::new(),
        }
    }

    fn key(cell: &FlowCell) -> (i32, i32) {
        (cell.at[1], cell.at[0])
    }

    /// Checks the map and puts its cells in order, the last of any repeated cell kept.
    pub fn normalised(mut self) -> Result<Self, String> {
        if !(self.cell.is_finite() && self.cell > 0.0) {
            return Err(format!("a flow map's cells are {} m across", self.cell));
        }
        if self
            .cells
            .iter()
            .any(|c| !(c.flow[0].is_finite() && c.flow[1].is_finite() && c.weight.is_finite()))
        {
            return Err("a flow map's cell is not a number".into());
        }
        // Stable, so of repeated cells the last stays last; then keep it alone.
        self.cells.sort_by_key(Self::key);
        let mut cells: Vec<FlowCell> = Vec::with_capacity(self.cells.len());
        for mut cell in self.cells {
            cell.weight = cell.weight.clamp(0.0, 1.0);
            match cells.last_mut() {
                Some(last) if last.at == cell.at => *last = cell,
                _ => cells.push(cell),
            }
        }
        cells.retain(|c| c.weight >= FORGOTTEN);
        self.cells = cells;
        Ok(self)
    }

    /// The painted cell `[i, j]`, if painted.
    pub fn get(&self, i: i32, j: i32) -> Option<&FlowCell> {
        self.cells
            .binary_search_by_key(&(j, i), Self::key)
            .ok()
            .map(|index| &self.cells[index])
    }

    /// The painted flow over a point and how much of the spline's it replaces, 0 to 1, blended
    /// between the four nearest cell centres; `None` where nothing is painted.
    pub fn sample(&self, x: f32, z: f32) -> Option<([f32; 2], f32)> {
        if self.cells.is_empty() {
            return None;
        }
        let (u, v) = (x / self.cell - 0.5, z / self.cell - 0.5);
        let (i0, j0) = (libm::floorf(u), libm::floorf(v));
        let (fx, fz) = (u - i0, v - j0);
        let (i0, j0) = (i0 as i32, j0 as i32);
        let mut weight = 0.0f32;
        let mut flow = [0.0f32; 2];
        for (di, dj, b) in [
            (0, 0, (1.0 - fx) * (1.0 - fz)),
            (1, 0, fx * (1.0 - fz)),
            (0, 1, (1.0 - fx) * fz),
            (1, 1, fx * fz),
        ] {
            if let Some(cell) = self.get(i0 + di, j0 + dj) {
                let w = b * cell.weight;
                weight += w;
                flow[0] += w * cell.flow[0];
                flow[1] += w * cell.flow[1];
            }
        }
        (weight > 0.0).then(|| ([flow[0] / weight, flow[1] / weight], weight.min(1.0)))
    }

    /// The cells whose centres lie within `radius` of `(x, z)`, with how near each is: 1 at the
    /// centre falling smoothly to 0 at the edge.
    fn under(&self, x: f32, z: f32, radius: f32) -> Vec<([i32; 2], f32)> {
        let radius = radius.max(1e-3);
        let lo = [
            libm::floorf((x - radius) / self.cell) as i32,
            libm::floorf((z - radius) / self.cell) as i32,
        ];
        let hi = [
            libm::floorf((x + radius) / self.cell) as i32,
            libm::floorf((z + radius) / self.cell) as i32,
        ];
        let mut out = Vec::new();
        for j in lo[1]..=hi[1] {
            for i in lo[0]..=hi[0] {
                let (cx, cz) = ((i as f32 + 0.5) * self.cell, (j as f32 + 0.5) * self.cell);
                let d = libm::sqrtf((cx - x) * (cx - x) + (cz - z) * (cz - z)) / radius;
                if d < 1.0 {
                    let near = 1.0 - d;
                    out.push(([i, j], near * near * (3.0 - 2.0 * near)));
                }
            }
        }
        out
    }

    /// Paints `flow` (m/s in XZ) into the cells within `radius` of `(x, z)`, `strength` 0 to 1 of
    /// the way at the brush's centre.
    pub fn paint(&mut self, x: f32, z: f32, radius: f32, flow: [f32; 2], strength: f32) {
        let strength = strength.clamp(0.0, 1.0);
        for (at, near) in self.under(x, z, radius) {
            let a = strength * near;
            let current = self.get(at[0], at[1]).copied().unwrap_or(FlowCell {
                at,
                flow,
                weight: 0.0,
            });
            let cell = FlowCell {
                at,
                flow: [
                    current.flow[0] + (flow[0] - current.flow[0]) * a,
                    current.flow[1] + (flow[1] - current.flow[1]) * a,
                ],
                weight: current.weight + (1.0 - current.weight) * a,
            };
            self.put(cell);
        }
    }

    /// Wipes the painting within `radius` of `(x, z)` back towards the spline's flow.
    pub fn erase(&mut self, x: f32, z: f32, radius: f32, strength: f32) {
        let strength = strength.clamp(0.0, 1.0);
        for (at, near) in self.under(x, z, radius) {
            if let Some(mut cell) = self.get(at[0], at[1]).copied() {
                cell.weight *= 1.0 - strength * near;
                self.put(cell);
            }
        }
    }

    fn put(&mut self, cell: FlowCell) {
        match self
            .cells
            .binary_search_by_key(&Self::key(&cell), Self::key)
        {
            Ok(index) if cell.weight < FORGOTTEN => {
                self.cells.remove(index);
            }
            Ok(index) => self.cells[index] = cell,
            Err(_) if cell.weight < FORGOTTEN => {}
            Err(index) => self.cells.insert(index, cell),
        }
    }
}

/// How much higher waves made for `designed` m/s of wind are under `wind`: the square of the
/// ratio, up to four.
pub fn weather_scale(designed: f32, wind: f32) -> f32 {
    let ratio = wind.max(0.0) / designed.max(0.1);
    (ratio * ratio).min(4.0)
}

/// What a body is like at a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// The surface height, waves included.
    pub height: f32,
    /// The water's flow along the surface, m/s in XZ.
    pub flow: [f32; 2],
}

/// The nearest point of a polyline: the segment index, the parameter along it, and the
/// squared XZ distance.
fn nearest(points: &[[f32; 3]], x: f32, z: f32) -> Option<(usize, f32, f32)> {
    let mut best: Option<(usize, f32, f32)> = None;
    for (i, w) in points.windows(2).enumerate() {
        let (dx, dz) = (w[1][0] - w[0][0], w[1][2] - w[0][2]);
        let length = dx * dx + dz * dz;
        let t = if length > 0.0 {
            (((x - w[0][0]) * dx + (z - w[0][2]) * dz) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (px, pz) = (w[0][0] + dx * t, w[0][2] + dz * t);
        let d2 = (x - px) * (x - px) + (z - pz) * (z - pz);
        if best.is_none_or(|b| d2 < b.2) {
            best = Some((i, t, d2));
        }
    }
    best
}

/// Whether a point is inside a closed outline (even-odd).
pub fn inside(outline: &[[f32; 2]], x: f32, z: f32) -> bool {
    let mut inside = false;
    let n = outline.len();
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + n - 1) % n]);
        if (a[1] > z) != (b[1] > z) && x < (b[0] - a[0]) * (z - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// The distance from a point to an outline's edge.
pub fn edge_distance(outline: &[[f32; 2]], x: f32, z: f32) -> f32 {
    let n = outline.len();
    let mut best = f32::MAX;
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let length = dx * dx + dz * dz;
        let t = if length > 0.0 {
            (((x - a[0]) * dx + (z - a[1]) * dz) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (px, pz) = (a[0] + dx * t, a[1] + dz * t);
        best = best.min(libm::sqrtf((x - px) * (x - px) + (z - pz) * (z - pz)));
    }
    best
}

impl WaterBody {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut body: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if let Some(map) = body.flow_map.take() {
            body.flow_map = Some(map.normalised()?);
        }
        match &body.shape {
            Shape::Lake { shore } if shore.len() < 3 => {
                Err("a lake's shore needs three points or more".into())
            }
            Shape::River { points, .. } if points.len() < 2 => {
                Err("a river needs two points or more".into())
            }
            _ => Ok(body),
        }
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a water body serializes")
    }

    /// Its look as a colour and how far one sees through it, in metres: what
    /// [`WaterBody::set_look`] takes.
    pub fn look(&self) -> ([f32; 3], f32) {
        let colour = std::array::from_fn(|c| {
            self.scattering[c] / (self.absorption[c] + self.scattering[c]).max(1e-4)
        });
        let mean = self.absorption.iter().sum::<f32>() / 3.0;
        (colour, CLEAR / mean.max(1e-4))
    }

    /// Gives it a colour (each channel 0 to 1) and a clarity: the metres of it through which
    /// almost nothing is seen.
    pub fn set_look(&mut self, colour: [f32; 3], clarity: f32) {
        let absorbed = CLEAR / clarity.clamp(0.02, 1000.0);
        self.absorption = [absorbed; 3];
        self.scattering = colour.map(|c| {
            let c = c.clamp(0.0, 0.95);
            absorbed * c / (1.0 - c)
        });
    }

    /// Its waves.
    pub fn wave_set(&self) -> Waves {
        self.waves
            .as_ref()
            .map(Waves::from_settings)
            .unwrap_or_default()
    }

    /// The waves on it under a weather whose steady wind is `wind` m/s: its own waves, swollen
    /// or calmed by the wind when they follow the weather (see
    /// [`WaveSettings::follow_weather`]).
    pub fn wave_set_in(&self, wind: Option<f32>) -> Waves {
        let waves = self.wave_set();
        match (&self.waves, wind) {
            (Some(settings), Some(wind)) if settings.follow_weather => {
                waves.scaled(weather_scale(settings.wind_speed, wind))
            }
            _ => waves,
        }
    }

    /// Whether its waves follow the weather.
    pub fn follows_weather(&self) -> bool {
        self.waves.as_ref().is_some_and(|w| w.follow_weather)
    }

    /// The signed distance into the body from its edge at a point (positive inside), and its
    /// rest level there; `None` for an ocean, which has no edge.
    pub fn edge(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        match &self.shape {
            // Kept off some ground, it has an edge there and nowhere else.
            Shape::Ocean => self
                .dry
                .as_ref()
                .is_some_and(|dry| dry.contains(x, z))
                .then_some((-1e6, self.level)),
            Shape::Basin(bed) => Some((bed.edge(x, z, self.level), self.level)),
            Shape::Lake { shore } => {
                let d = edge_distance(shore, x, z);
                Some((if inside(shore, x, z) { d } else { -d }, self.level))
            }
            Shape::River { points, width } => {
                let (i, t, d2) = nearest(points, x, z)?;
                let level = points[i][1] + (points[i + 1][1] - points[i][1]) * t;
                Some((width * 0.5 - libm::sqrtf(d2), level))
            }
            Shape::Custom { min, max } => {
                let d = (x - min[0]).min(max[0] - x).min(z - min[1]).min(max[1] - z);
                Some((d, self.level))
            }
        }
    }

    /// Whether the point is over the water.
    pub fn contains(&self, x: f32, z: f32) -> bool {
        self.edge(x, z).is_none_or(|(d, _)| d >= 0.0)
    }

    /// The point of the water nearest `(x, z)`: the point itself in the water, otherwise the
    /// nearest point of its edge.
    pub fn nearest_water(&self, x: f32, z: f32) -> [f32; 2] {
        if self.contains(x, z) {
            return [x, z];
        }
        match &self.shape {
            Shape::Ocean => [x, z],
            Shape::Basin(bed) => bed.nearest_wet(x, z, self.level).unwrap_or([f32::MAX; 2]),
            Shape::Lake { shore } => {
                let n = shore.len();
                let mut best = ([x, z], f32::MAX);
                for i in 0..n {
                    let (a, b) = (shore[i], shore[(i + 1) % n]);
                    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                    let length = dx * dx + dz * dz;
                    let t = if length > 0.0 {
                        (((x - a[0]) * dx + (z - a[1]) * dz) / length).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let p = [a[0] + dx * t, a[1] + dz * t];
                    let d = (x - p[0]) * (x - p[0]) + (z - p[1]) * (z - p[1]);
                    if d < best.1 {
                        best = (p, d);
                    }
                }
                best.0
            }
            Shape::River { points, width } => {
                let Some((i, t, d2)) = nearest(points, x, z) else {
                    return [x, z];
                };
                let (a, b) = (points[i], points[i + 1]);
                let c = [a[0] + (b[0] - a[0]) * t, a[2] + (b[2] - a[2]) * t];
                let d = libm::sqrtf(d2).max(1e-6);
                let reach = (width * 0.5).min(d);
                [c[0] + (x - c[0]) / d * reach, c[1] + (z - c[1]) / d * reach]
            }
            Shape::Custom { min, max } => [x.clamp(min[0], max[0]), z.clamp(min[1], max[1])],
        }
    }

    /// How loud its ambience is at its loudest under `waves` (its own, or the weather's), 0 to
    /// 1: a river by its flow (full at 3 m/s), anything else by the waves' significant height
    /// (full at two metres). Never quite silent, so a millpond still laps.
    pub fn ambience_level(&self, waves: &Waves) -> f32 {
        let level = match self.shape {
            Shape::River { .. } => self.flow_speed / 3.0,
            _ => waves.significant_height() / 2.0,
        };
        level.clamp(0.15, 1.0)
    }

    /// Its extent in XZ, `(min, max)`; `None` for an ocean, which has none.
    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        let grow = |points: &mut dyn Iterator<Item = [f32; 2]>, by: f32| {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in points {
                lo = [lo[0].min(p[0] - by), lo[1].min(p[1] - by)];
                hi = [hi[0].max(p[0] + by), hi[1].max(p[1] + by)];
            }
            (lo[0] <= hi[0]).then_some((lo, hi))
        };
        match &self.shape {
            Shape::Ocean => None,
            Shape::Lake { shore } => grow(&mut shore.iter().copied(), 0.0),
            Shape::River { points, width } => {
                grow(&mut points.iter().map(|p| [p[0], p[2]]), width * 0.5)
            }
            Shape::Custom { min, max } => Some((*min, *max)),
            Shape::Basin(bed) => Some((bed.min, bed.max())),
        }
    }

    /// The rest level over a point (a river's slopes along it).
    pub fn rest_level(&self, x: f32, z: f32) -> f32 {
        self.edge(x, z).map_or(self.level, |(_, level)| level)
    }

    /// The surface and flow over a point at time `t`, or `None` off the body. `waves` is
    /// [`WaterBody::wave_set`], made once.
    pub fn sample(&self, waves: &Waves, x: f32, z: f32, t: f64) -> Option<Sample> {
        let level = match self.edge(x, z) {
            Some((d, _)) if d < 0.0 => return None,
            Some((_, level)) => level,
            None => self.level,
        };
        Some(Sample {
            height: level + waves.height_at(x, z, t),
            flow: self.flow(x, z),
        })
    }

    /// The flow at a point: a river's along its spline, fastest in the middle, still water
    /// elsewhere, and where flow is painted ([`WaterBody::flow_map`]) blended toward the
    /// painting.
    pub fn flow(&self, x: f32, z: f32) -> [f32; 2] {
        let mut flow = self.painted_flow(x, z);
        for inflow in &self.inflows {
            let ([ix, iz], _) = inflow.effect(x, z, self.rest_level(x, z));
            flow = [flow[0] + ix, flow[1] + iz];
        }
        flow
    }

    /// How white what pours in makes the water at a point, 0 to 1.
    pub fn churn(&self, x: f32, z: f32) -> f32 {
        let level = self.level;
        self.inflows
            .iter()
            .map(|inflow| inflow.effect(x, z, level).1)
            .fold(0.0, f32::max)
    }

    fn painted_flow(&self, x: f32, z: f32) -> [f32; 2] {
        let spline = self.spline_flow(x, z);
        match self.flow_map.as_ref().and_then(|map| map.sample(x, z)) {
            Some((painted, weight)) => [
                spline[0] + (painted[0] - spline[0]) * weight,
                spline[1] + (painted[1] - spline[1]) * weight,
            ],
            None => spline,
        }
    }

    /// The flow a river's spline gives a point, before any painting.
    pub fn spline_flow(&self, x: f32, z: f32) -> [f32; 2] {
        let Shape::River { points, width } = &self.shape else {
            return [0.0, 0.0];
        };
        let Some((i, _, d2)) = nearest(points, x, z) else {
            return [0.0, 0.0];
        };
        let (dx, dz) = (
            points[i + 1][0] - points[i][0],
            points[i + 1][2] - points[i][2],
        );
        let length = libm::sqrtf(dx * dx + dz * dz).max(1e-6);
        let across = (libm::sqrtf(d2) / (width * 0.5).max(1e-3)).min(1.0);
        let speed = self.flow_speed * (1.0 - across * across);
        [dx / length * speed, dz / length * speed]
    }

    /// The bed this body carves at a point and how much it wants it (0 to 1), or `None` where
    /// it leaves the ground alone: from `depth` below its level in the middle up to its level
    /// at the edge over `shore` metres, then a bank rising a metre for every two beyond.
    pub fn carve(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        if matches!(self.shape, Shape::Basin(_) | Shape::Ocean) {
            return None;
        }
        let (d, level) = self.edge(x, z)?;
        let s = self.shore.max(0.01);
        if d >= 0.0 {
            let t = (d / s).min(1.0);
            let profile = t * t * (3.0 - 2.0 * t);
            Some((level - self.depth * profile, 1.0))
        } else if -d <= s {
            let fade = 1.0 - (-d / s);
            Some((level + (-d) * 0.5, fade * fade * (3.0 - 2.0 * fade)))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lake() -> WaterBody {
        WaterBody::parse(
            "(shape: Lake(shore: [(-50.0, -30.0), (60.0, -40.0), (70.0, 40.0), (-40.0, 50.0)]), level: 12.0, depth: 6.0, shore: 10.0)",
        )
        .unwrap()
    }

    #[test]
    fn a_lake_is_where_its_shore_says() {
        let lake = lake();
        assert!(lake.contains(0.0, 0.0));
        assert!(!lake.contains(100.0, 0.0));
        let waves = lake.wave_set();
        assert_eq!(lake.sample(&waves, 0.0, 0.0, 1.0).unwrap().height, 12.0);
        assert!(lake.sample(&waves, 100.0, 0.0, 1.0).is_none());
        assert_eq!(WaterBody::parse(&lake.to_ron()).unwrap(), lake);
    }

    #[test]
    fn a_lakes_carve_meets_its_level_at_the_shore() {
        let lake = lake();
        // Walk the shore: the carved bed there is the water level.
        let WaterBody {
            shape: Shape::Lake { shore },
            ..
        } = &lake
        else {
            unreachable!()
        };
        for i in 0..shore.len() {
            let (a, b) = (shore[i], shore[(i + 1) % shore.len()]);
            for k in 0..10 {
                let t = k as f32 / 10.0;
                let (x, z) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
                let (bed, weight) = lake.carve(x, z).unwrap();
                assert!((bed - 12.0).abs() < 1e-3, "({x}, {z}): {bed}");
                assert!(weight > 0.99);
            }
        }
        // Deepest in the middle, untouched far away.
        assert!((lake.carve(5.0, 5.0).unwrap().0 - 6.0).abs() < 1e-3);
        assert!(lake.carve(200.0, 0.0).is_none());
    }

    #[test]
    fn a_river_flows_along_its_spline() {
        let river = WaterBody::parse(
            "(shape: River(points: [(0.0, 10.0, 0.0), (100.0, 8.0, 0.0), (100.0, 6.0, 100.0)], width: 12.0), flow_speed: 2.0)",
        )
        .unwrap();
        let f = river.flow(50.0, 0.0);
        assert!((f[0] - 2.0).abs() < 1e-5 && f[1].abs() < 1e-5, "{f:?}");
        let g = river.flow(100.0, 60.0);
        assert!(g[0].abs() < 1e-5 && (g[1] - 2.0).abs() < 1e-5, "{g:?}");
        // Slower near the banks, nothing off the river.
        assert!(river.flow(50.0, 5.0)[0] < 1.0);
        assert!(!river.contains(50.0, 20.0));
        assert!((river.rest_level(50.0, 0.0) - 9.0).abs() < 1e-5);
    }

    #[test]
    fn painted_flow_turns_a_river_where_it_is_painted_and_nowhere_else() {
        let mut river = WaterBody::parse(
            "(shape: River(points: [(0.0, 10.0, 0.0), (100.0, 8.0, 0.0)], width: 12.0), flow_speed: 2.0)",
        )
        .unwrap();
        let before = river.clone();
        let mut map = FlowMap::new(1.0);
        // An eddy at x = 50: the water turned back upstream and across.
        for _ in 0..8 {
            map.paint(50.0, 0.0, 3.0, [-1.0, 0.5], 0.6);
        }
        river.flow_map = Some(map);
        let turned = river.flow(50.0, 0.0);
        assert!(turned[0] < -0.8 && turned[1] > 0.4, "{turned:?}");
        // Far from the painting the spline's flow is untouched, bit for bit.
        for (x, z) in [(20.0, 0.0), (80.0, 2.0), (50.0, 5.5)] {
            assert_eq!(
                river.flow(x, z).map(f32::to_bits),
                before.flow(x, z).map(f32::to_bits)
            );
        }
        // At the brush's edge it blends.
        let edge = river.flow(52.5, 0.0);
        assert!(edge[0] > turned[0] && edge[0] < 2.0, "{edge:?}");
        // It is saved in the body's file and read back the same.
        let again = WaterBody::parse(&river.to_ron()).unwrap();
        assert_eq!(again, river);
        assert_eq!(again.flow(50.0, 0.0), turned);
        // The surface mesh carries it.
        let mesh = crate::mesh::surface_mesh(&river, 1.0);
        let at = mesh
            .positions
            .iter()
            .position(|p| (p[0] - 50.0).abs() < 0.6 && p[2].abs() < 0.6)
            .unwrap();
        assert!(mesh.flow[at][0] < 0.0, "{:?}", mesh.flow[at]);
        // Erased, the spline's flow comes back.
        let mut wiped = river.clone();
        for _ in 0..40 {
            wiped.flow_map.as_mut().unwrap().erase(50.0, 0.0, 4.0, 1.0);
        }
        assert!(wiped.flow_map.as_ref().unwrap().cells.is_empty());
        assert_eq!(wiped.flow(50.0, 0.0), before.flow(50.0, 0.0));
        // A broken map is refused.
        assert!(
            WaterBody::parse("(shape: Ocean, flow_map: Some((cell: 0.0, cells: [])))").is_err()
        );
        // A body without a map writes no `flow_map`.
        assert!(!before.to_ron().contains("flow_map"));
    }

    #[test]
    fn an_ocean_stays_off_ground_kept_dry() {
        let mut sea = WaterBody::parse("(shape: Ocean, level: 2.0)").unwrap();
        let mut dry = DryMask::default();
        dry.stroke(&[[0.0, 0.0], [40.0, 0.0]], 5.0, true);
        sea.dry = Some(dry.into());
        let waves = sea.wave_set();
        assert!(!sea.contains(20.0, 1.0) && sea.sample(&waves, 20.0, 1.0, 0.0).is_none());
        assert!(sea.contains(20.0, 9.0) && sea.carve(20.0, 1.0).is_none());
        assert!(!sea.to_ron().contains("dry"));
    }

    #[test]
    fn what_pours_in_lands_foams_and_runs_on() {
        let mut pool = WaterBody::parse(
            "(shape: Custom(min: (-50.0, -50.0), max: (50.0, 50.0)), level: 1.0, inflows: [\
             (point: (0.0, 6.0, 0.0), direction: (1.0, 0.0, 0.0), speed: 4.0, width: 3.0)])",
        )
        .unwrap();
        let inflow = pool.inflows[0];
        let t = inflow.fall(1.0);
        let [x, y, _] = inflow.at(t);
        assert!((y - 1.0).abs() < 1e-3 && (x - 4.0 * t).abs() < 1e-3);
        assert!(pool.churn(x, 0.0) > 0.9 && pool.churn(-40.0, 0.0) == 0.0);
        assert!(pool.flow(x + 3.0, 0.0)[0] > 1.0);
        assert_eq!(pool.flow(x, 40.0), [0.0, 0.0]);
        // Straight down, it runs out every way.
        pool.inflows[0].direction = [0.0, -1.0, 0.0];
        assert!(pool.flow(3.0, 0.0)[0] > 0.0 && pool.flow(-3.0, 0.0)[0] < 0.0);
    }

    #[test]
    fn a_look_comes_back_as_it_was_given() {
        let mut body = lake();
        body.set_look([0.4, 0.3, 0.1], 0.5);
        let (colour, clarity) = body.look();
        assert!((clarity - 0.5).abs() < 1e-4);
        assert!((colour[0] - 0.4).abs() < 1e-4 && (colour[2] - 0.1).abs() < 1e-4);
    }
}
