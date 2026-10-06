//! The skies as the GPU bake sees them.
//!
//! A hemisphere is a formula and goes to the shader as one colour; an environment cube map
//! goes as its texels, and the shader samples it as [`CubeMap::sample`] does. The atmosphere
//! is the one that cannot go as it is: [`Atmosphere::radiance`] integrates the air along the
//! view ray, and each step of that integrates it again towards the sun and around the sphere
//! for multiple scattering -- about a million exponentials a call, which is why the CPU bake
//! spends most of an outdoor bake in it. The GPU bake tabulates it instead, once per bake, and
//! interpolates.
//!
//! # The table
//!
//! [`AtmosphereTable`] holds the sky by elevation and by azimuth *from the sun*, 0 to pi: the
//! model is mirror-symmetric about the sun's vertical plane, so half the sphere is the whole
//! of it. Both axes are packed towards where the sky changes fastest:
//!
//! - The rows are two tables, one above the horizon and one below it, each spaced by the
//!   square root of the angle from the horizon, as Hillaire's sky-view table spaces them. The
//!   horizon is where the ground cuts the sky off -- a little below level, seen from above the
//!   ground -- and is a step, not a gradient: bright sky above it, dim ground below. Two
//!   tables that meet there and are never interpolated across it keep the step sharp; the
//!   first rows either side are 0.09 degrees from it, the eighth 5.6.
//! - The columns are spaced by the square root of the azimuth from the sun, which packs them
//!   into the aerosols' forward-scattering halo: the first after the sun's is 0.2 degrees round
//!   from it, the eighth 11 degrees, the last 11 degrees from the one before.
//!
//! [`COLUMNS`] x [`ROWS`] is 33 x 66: 2,178 evaluations of the model, which on this machine
//! (12 threads) is about four seconds, once per sky -- against the thousands of evaluations a
//! probe makes on the CPU.
//!
//! What it costs in accuracy is measured by this module's tests against the model itself, over
//! a thousand directions, for a sun high in the sky and one just above the horizon (where the
//! sky's gradients are steepest): `the_table_follows_the_model`, which prints what it
//! measured. With the sun 35 degrees up, the worst direction is 0.4 % from the model (0.9 %
//! within 15 degrees of the sun or 3 of the horizon) and the L1 spherical harmonics, which are
//! all a probe keeps of the sky, 0.02 % of band 0; with the sun 3 degrees up, 0.9 % (2.7 %
//! near the sun and the horizon) and 0.19 %. `tests/gpu.rs` measures what reaches a baked
//! probe: at most 0.22 % of its brightness.
//!
//! The table before this one interpolated across the horizon like the rest of the sky, and at
//! sunset it was the largest error in the bake: a floor's bounces look along the horizon
//! under the sun, where a degree-wide blur between the brightest sky and the ground put a
//! probe 9 % out in one coefficient.

use std::f32::consts::{FRAC_PI_2, PI};

use ackee_asset::atmosphere::Atmosphere;
use ackee_asset::environment::CubeMap;
use glam::Vec3;
use rayon::prelude::*;

/// Columns by azimuth from the sun, from towards it (0) to away from it (pi), spaced by the
/// azimuth's square root.
pub const COLUMNS: u32 = 33;
/// Rows in each half of the table: below the horizon (straight down first) and above it (the
/// horizon first).
pub const HALF_ROWS: u32 = 33;
/// Rows in all.
pub const ROWS: u32 = 2 * HALF_ROWS;

/// How far either side of the horizon its two rows are evaluated, in radians: enough that
/// the model's own test of whether a ray meets the ground, in f32, is never in doubt.
const HORIZON_MARGIN: f32 = 2e-4;

/// The sky of [`crate::scene::Sky::Atmosphere`] (sun colour included) at [`COLUMNS`] x
/// [`ROWS`] directions.
#[derive(Debug, Clone, PartialEq)]
pub struct AtmosphereTable {
    /// The sun's direction across the ground, unit length in x and z: azimuth 0.
    pub sun_across: [f32; 2],
    /// The horizon's elevation, in radians: at or a little below zero, where the ground cuts
    /// the sky off.
    pub horizon: f32,
    /// Row by row: the half below the horizon from straight down, then the half above it from
    /// the horizon.
    pub texels: Vec<[f32; 3]>,
}

impl AtmosphereTable {
    /// Evaluates the model at every direction of the table (on the engine's pool).
    pub fn build(air: &Atmosphere, altitude_km: f32, sun: Vec3, sun_colour: Vec3) -> Self {
        let sun_across = sun_across(sun);
        let horizon = horizon(air, altitude_km);
        let texels = ackee_core::tasks::install(|| {
            (0..ROWS * COLUMNS)
                .into_par_iter()
                .map(|i| {
                    let direction = direction(sun_across, horizon, i % COLUMNS, i / COLUMNS);
                    (air.radiance(altitude_km, direction, sun) * sun_colour).to_array()
                })
                .collect()
        });
        Self {
            sun_across,
            horizon,
            texels,
        }
    }

    /// The table's radiance along `d`, as `bake.wgsl`'s `atmosphere_sample` computes it.
    pub fn sample(&self, d: Vec3) -> Vec3 {
        let latitude = d.y.clamp(-1.0, 1.0).asin();
        let half = (HALF_ROWS - 1) as f32;
        // The row, and the last row the interpolation may reach: the two halves never mix.
        let (y, last) = if latitude >= self.horizon {
            let s = ((latitude - self.horizon) / (FRAC_PI_2 - self.horizon))
                .clamp(0.0, 1.0)
                .sqrt();
            (HALF_ROWS as f32 + s * half, ROWS - 1)
        } else {
            let g = ((self.horizon - latitude) / (self.horizon + FRAC_PI_2))
                .clamp(0.0, 1.0)
                .sqrt();
            (half - g * half, HALF_ROWS - 1)
        };
        let [sx, sz] = self.sun_across;
        let along = d.x * sx + d.z * sz;
        let across = d.x * sz - d.z * sx;
        let azimuth = if along != 0.0 || across != 0.0 {
            across.atan2(along).abs()
        } else {
            0.0
        };
        let u = (azimuth / PI).clamp(0.0, 1.0).sqrt();
        let x = u * (COLUMNS - 1) as f32;
        let x0 = (x.floor() as u32).min(COLUMNS - 1);
        let y0 = (y.floor() as u32).min(last);
        let (x1, y1) = ((x0 + 1).min(COLUMNS - 1), (y0 + 1).min(last));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let texel = |x: u32, y: u32| Vec3::from(self.texels[(y * COLUMNS + x) as usize]);
        let top = texel(x0, y0).lerp(texel(x1, y0), fx);
        let bottom = texel(x0, y1).lerp(texel(x1, y1), fx);
        top.lerp(bottom, fy)
    }
}

/// The elevation below which a ray from `altitude_km` meets the ground, in radians.
fn horizon(air: &Atmosphere, altitude_km: f32) -> f32 {
    let r = air.planet_radius + altitude_km.max(0.0);
    let ratio = (air.planet_radius / r).clamp(0.0, 1.0);
    -(1.0 - ratio * ratio).max(0.0).sqrt().asin()
}

/// The sun's direction across the ground, or +X for a sun straight overhead (where every
/// azimuth is the same).
fn sun_across(sun: Vec3) -> [f32; 2] {
    let across = glam::Vec2::new(sun.x, sun.z);
    let length = across.length();
    if length > 1e-6 {
        (across / length).to_array()
    } else {
        [1.0, 0.0]
    }
}

/// The elevation of row `j`, in radians.
fn row_latitude(horizon: f32, j: u32) -> f32 {
    let half = (HALF_ROWS - 1) as f32;
    if j == HALF_ROWS {
        horizon + HORIZON_MARGIN
    } else if j == HALF_ROWS - 1 {
        horizon - HORIZON_MARGIN
    } else if j > HALF_ROWS {
        let s = (j - HALF_ROWS) as f32 / half;
        horizon + s * s * (FRAC_PI_2 - horizon)
    } else {
        let g = (HALF_ROWS - 1 - j) as f32 / half;
        horizon - g * g * (horizon + FRAC_PI_2)
    }
}

/// The direction through column `i`, row `j`.
fn direction(sun_across: [f32; 2], horizon: f32, i: u32, j: u32) -> Vec3 {
    let u = i as f32 / (COLUMNS - 1) as f32;
    let azimuth = u * u * PI;
    let latitude = row_latitude(horizon, j);
    let [sx, sz] = sun_across;
    // Azimuth 0 is towards the sun, pi/2 is (sz, -sx): the side `sample`'s `across` counts
    // positive.
    let (sin_a, cos_a) = azimuth.sin_cos();
    let horizontal = Vec3::new(cos_a * sx + sin_a * sz, 0.0, cos_a * sz - sin_a * sx);
    (horizontal * latitude.cos() + Vec3::Y * latitude.sin()).normalize_or(Vec3::Y)
}

/// A cube map as `bake.wgsl` reads it: three floats a texel, face by face.
pub fn cube_floats(cube: &CubeMap) -> Vec<f32> {
    cube.texels.iter().flatten().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::probes::{SH_L0, SH_L1};

    /// Evenly spread directions over the sphere.
    fn fibonacci(count: usize) -> Vec<Vec3> {
        let golden = PI * (3.0 - 5f32.sqrt());
        (0..count)
            .map(|i| {
                let y = 1.0 - 2.0 * (i as f32 + 0.5) / count as f32;
                let r = (1.0 - y * y).max(0.0).sqrt();
                let phi = golden * i as f32;
                Vec3::new(r * phi.cos(), y, r * phi.sin())
            })
            .collect()
    }

    fn project(directions: &[Vec3], radiance: &[Vec3]) -> [Vec3; 4] {
        let mut sh = [Vec3::ZERO; 4];
        for (d, r) in directions.iter().zip(radiance) {
            sh[0] += *r * SH_L0;
            sh[1] += *r * (SH_L1 * d.y);
            sh[2] += *r * (SH_L1 * d.z);
            sh[3] += *r * (SH_L1 * d.x);
        }
        sh.map(|c| c * (4.0 * PI / directions.len() as f32))
    }

    #[test]
    fn grid_directions_land_on_their_texels() {
        let sun = Vec3::new(0.3, 0.5, -0.8);
        let horizon = horizon(&Atmosphere::default(), 0.2);
        assert!(
            (-0.6f32.to_radians()..-0.3f32.to_radians()).contains(&horizon),
            "200 m up, the horizon dips about half a degree: {}",
            horizon.to_degrees()
        );
        let table = AtmosphereTable {
            sun_across: sun_across(sun),
            horizon,
            texels: (0..ROWS * COLUMNS)
                .map(|i| [(i % COLUMNS) as f32, (i / COLUMNS) as f32, 0.0])
                .collect(),
        };
        // Not the two poles, where every azimuth is the same direction, nor the two horizon
        // rows, which are evaluated a hair either side of it.
        for j in (1..ROWS - 1).filter(|j| !(HALF_ROWS - 1..=HALF_ROWS).contains(j)) {
            for i in 0..COLUMNS {
                let found = table.sample(direction(table.sun_across, horizon, i, j));
                assert!(
                    (found.x - i as f32).abs() < 0.02 && (found.y - j as f32).abs() < 0.05,
                    "column {i}, row {j}: {found}"
                );
            }
        }
        // Either side of the horizon, the two halves never mix.
        let level = |e: f32| Vec3::new(e.cos(), e.sin(), 0.0);
        let below = table.sample(level(horizon - 1e-5)).y;
        let above = table.sample(level(horizon + 1e-5)).y;
        assert!((31.0..=(HALF_ROWS - 1) as f32).contains(&below), "{below}");
        assert!((HALF_ROWS as f32..34.0).contains(&above), "{above}");
    }

    /// The tabulation error, measured against the model (see the module documentation).
    #[test]
    fn the_table_follows_the_model() {
        let air = Atmosphere::default();
        let directions = fibonacci(1024);
        for (elevation, colour) in [(35.0f32, Vec3::new(1.0, 0.95, 0.9)), (3.0, Vec3::ONE)] {
            let e = elevation.to_radians();
            let sun = Vec3::new(e.cos() * 0.6, e.sin(), e.cos() * -0.8).normalize();
            let table = AtmosphereTable::build(&air, 0.2, sun, colour);
            let exact: Vec<Vec3> = ackee_core::tasks::install(|| {
                directions
                    .par_iter()
                    .map(|d| air.radiance(0.2, *d, sun) * colour)
                    .collect()
            });
            let tabulated: Vec<Vec3> = directions.iter().map(|d| table.sample(*d)).collect();
            // Per direction, relative to the model there: away from the sun's halo (within 15
            // degrees of it) and the horizon (within 3 degrees), and in them.
            let (mut worst, mut worst_near) = (0.0f32, 0.0f32);
            for ((d, a), b) in directions.iter().zip(&exact).zip(&tabulated) {
                let error = (*a - *b).abs().max_element() / a.max_element().max(1e-6);
                if d.dot(sun) > 15f32.to_radians().cos() || d.y.abs() < 3f32.to_radians().sin() {
                    worst_near = worst_near.max(error);
                } else {
                    worst = worst.max(error);
                }
            }
            let (sa, sb) = (
                project(&directions, &exact),
                project(&directions, &tabulated),
            );
            let scale = sa[0].max_element();
            let sh_error = sa
                .iter()
                .zip(&sb)
                .map(|(a, b)| (*a - *b).abs().max_element() / scale)
                .fold(0.0f32, f32::max);
            println!(
                "sun {elevation} degrees up: worst direction {:.2} % (near the sun or the \
                 horizon {:.2} %), L1 SH {:.3} % of band 0",
                worst * 100.0,
                worst_near * 100.0,
                sh_error * 100.0
            );
            assert!(worst < 0.02, "sun at {elevation}: {worst}");
            assert!(worst_near < 0.1, "sun at {elevation}: {worst_near}");
            assert!(sh_error < 0.003, "sun at {elevation}: {sh_error}");
        }
    }
}
