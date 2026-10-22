//! Water bodies (Phase 52a): an ocean, a lake, a river or a custom footprint, with its level,
//! waves, flow and how it carves the ground.
//!
//! Positions are in the body entity's space (its translation taken off): XZ in metres, Y up.
//! A `*.water.ron` file holds one [`WaterBody`].

use serde::{Deserialize, Serialize};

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
        let body: Self = ron::from_str(text).map_err(|e| e.to_string())?;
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
            Shape::Ocean => None,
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

    /// The flow at a point: a river's along its spline, fastest in the middle; still water
    /// elsewhere.
    pub fn flow(&self, x: f32, z: f32) -> [f32; 2] {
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
}
