//! Waves (Phase 52b): a sum of Gerstner waves drawn from a JONSWAP spectrum.
//!
//! The authoritative surface is a function of position, time and seed alone, evaluated in
//! closed form with `libm`, so gameplay's height queries, buoyancy and replication are the same
//! on every machine; the renderer evaluates the same constants on the GPU and adds only visual
//! detail on top.
//!
//! The spectrum (Hasselmann et al. 1973) is set by the wind's speed and fetch: the peak
//! frequency `ωp = 22 (g² / (U F))^⅓`, the Phillips constant `α = 0.076 (U² / (F g))^0.22` and
//! the peak enhancement `γ = 3.3`. Its frequencies from half the peak to four times it are cut
//! into `count` bands, each one wave with the band's energy (`a = √(2 S(ω) Δω)`) at the deep
//! water wavenumber `k = ω² / g`, heading the wind's way spread by a cos² distribution. The
//! seed picks each wave's direction within the spread and its phase.

use serde::{Deserialize, Serialize};

/// Standard gravity, m/s².
pub const G: f32 = 9.81;

fn default_count() -> u32 {
    16
}
fn default_choppiness() -> f32 {
    0.6
}
fn default_spread() -> f32 {
    0.5
}
fn default_fetch() -> f32 {
    100_000.0
}

/// What makes the waves.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaveSettings {
    /// Wind speed ten metres up, m/s. Zero is a flat surface.
    pub wind_speed: f32,
    /// The distance the wind has blown over water, metres.
    #[serde(default = "default_fetch")]
    pub fetch: f32,
    /// Degrees from +X towards +Z the waves travel.
    #[serde(default)]
    pub direction: f32,
    /// 0 (every wave the wind's way) to 1 (spread over a half circle).
    #[serde(default = "default_spread")]
    pub spread: f32,
    /// 0 (sine waves) to 1 (sharp crests, the most before they loop).
    #[serde(default = "default_choppiness")]
    pub choppiness: f32,
    #[serde(default = "default_count")]
    pub count: u32,
    #[serde(default)]
    pub seed: u32,
    /// Whether the scene's weather drives the waves: their heights scale with the square of
    /// its steady wind over `wind_speed` (a fully developed sea's height goes as the wind's
    /// square), from flat in a calm to four times as high. The waves keep their lengths,
    /// directions and phases, so a rising wind swells the sea in place rather than making a
    /// new one.
    #[serde(default)]
    pub follow_weather: bool,
}

impl Default for WaveSettings {
    fn default() -> Self {
        Self {
            wind_speed: 6.0,
            fetch: default_fetch(),
            direction: 0.0,
            spread: default_spread(),
            choppiness: default_choppiness(),
            count: default_count(),
            seed: 0,
            follow_weather: false,
        }
    }
}

/// One Gerstner wave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wave {
    /// Unit direction of travel in XZ.
    pub direction: [f32; 2],
    /// Wavenumber, radians per metre.
    pub k: f32,
    /// Angular frequency, radians per second.
    pub omega: f32,
    pub amplitude: f32,
    /// Gerstner steepness: how far points move towards the crests.
    pub steepness: f32,
    pub phase: f32,
}

/// The surface: a sum of waves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Waves {
    pub waves: Vec<Wave>,
}

pub(crate) fn hash(a: u32, b: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

fn unit(a: u32, b: u32) -> f32 {
    (hash(a, b) >> 8) as f32 / 16_777_216.0
}

/// The JONSWAP spectral density at `omega` for wind `u` over fetch `f`.
pub fn jonswap(omega: f32, u: f32, f: f32) -> f32 {
    if omega <= 0.0 || u <= 0.0 {
        return 0.0;
    }
    let peak = 22.0 * libm::cbrtf(G * G / (u * f.max(1.0)));
    let alpha = 0.076 * libm::powf(u * u / (f.max(1.0) * G), 0.22);
    let sigma = if omega <= peak { 0.07 } else { 0.09 };
    let r = libm::expf(-(omega - peak) * (omega - peak) / (2.0 * sigma * sigma * peak * peak));
    let ratio = peak / omega;
    alpha * G * G / libm::powf(omega, 5.0)
        * libm::expf(-1.25 * ratio * ratio * ratio * ratio)
        * libm::powf(3.3, r)
}

/// The peak angular frequency of the spectrum.
pub fn peak_frequency(u: f32, f: f32) -> f32 {
    22.0 * libm::cbrtf(G * G / (u.max(0.01) * f.max(1.0)))
}

impl Waves {
    /// The waves a spectrum makes.
    pub fn from_settings(settings: &WaveSettings) -> Self {
        let count = settings.count.clamp(1, 64);
        if settings.wind_speed <= 0.0 {
            return Self::default();
        }
        let peak = peak_frequency(settings.wind_speed, settings.fetch);
        let (low, high) = (0.5 * peak, 4.0 * peak);
        // Geometric bands: more of them near the peak, where the energy is.
        let ratio = libm::powf(high / low, 1.0 / count as f32);
        let mean = settings.direction.to_radians();
        let mut waves = Vec::with_capacity(count as usize);
        let mut total = 0.0;
        for i in 0..count {
            let w0 = low * libm::powf(ratio, i as f32);
            let w1 = w0 * ratio;
            let omega = 0.5 * (w0 + w1);
            let amplitude =
                libm::sqrtf(2.0 * jonswap(omega, settings.wind_speed, settings.fetch) * (w1 - w0));
            // cos² spreading by rejection-free inversion: two uniforms averaged lean to the middle.
            let u = (unit(settings.seed, 2 * i) + unit(settings.seed, 2 * i + 1)) * 0.5 - 0.5;
            let angle = mean + u * settings.spread.clamp(0.0, 1.0) * std::f32::consts::PI;
            let phase = unit(settings.seed ^ 0xA5A5_5A5A, i) * std::f32::consts::TAU;
            let k = omega * omega / G;
            total += k * amplitude;
            waves.push(Wave {
                direction: [libm::cosf(angle), libm::sinf(angle)],
                k,
                omega,
                amplitude,
                steepness: 0.0,
                phase,
            });
        }
        // Steepness shared so the sum of `Q k a` is the choppiness: crests sharpen but never loop.
        let q = settings.choppiness.clamp(0.0, 1.0) / total.max(1e-6);
        for wave in &mut waves {
            wave.steepness = q;
        }
        Self { waves }
    }

    /// The same waves `factor` times as high. Steepness falls as the heights rise past the
    /// originals, so crests the settings kept from looping still do not loop.
    pub fn scaled(&self, factor: f32) -> Self {
        let factor = factor.max(0.0);
        let waves = self
            .waves
            .iter()
            .map(|wave| Wave {
                amplitude: wave.amplitude * factor,
                steepness: wave.steepness / factor.max(1.0),
                ..*wave
            })
            .collect();
        Self { waves }
    }

    /// Each wave's phase at an undisplaced point and time, reduced to one turn in f64 so it
    /// keeps its precision for hours.
    fn phase(wave: &Wave, x: f32, z: f32, t: f64) -> f32 {
        let along = f64::from(wave.k)
            * (f64::from(wave.direction[0]) * f64::from(x)
                + f64::from(wave.direction[1]) * f64::from(z));
        let p = along - f64::from(wave.omega) * t + f64::from(wave.phase);
        p.rem_euclid(std::f64::consts::TAU) as f32
    }

    /// Where the surface point that starts at `(x, z)` is at time `t`: its displacement.
    pub fn displacement(&self, x: f32, z: f32, t: f64) -> [f32; 3] {
        let mut d = [0.0f32; 3];
        for wave in &self.waves {
            let theta = Self::phase(wave, x, z, t);
            let (s, c) = (libm::sinf(theta), libm::cosf(theta));
            let horizontal = wave.steepness * wave.amplitude * c;
            d[0] += horizontal * wave.direction[0];
            d[1] += wave.amplitude * s;
            d[2] += horizontal * wave.direction[1];
        }
        d
    }

    /// The surface's height above its rest level over the world point `(x, z)`: the
    /// horizontal displacement inverted by a few fixed-point steps.
    pub fn height_at(&self, x: f32, z: f32, t: f64) -> f32 {
        if self.waves.is_empty() {
            return 0.0;
        }
        let (mut px, mut pz) = (x, z);
        for _ in 0..4 {
            let d = self.displacement(px, pz, t);
            px = x - d[0];
            pz = z - d[2];
        }
        self.displacement(px, pz, t)[1]
    }

    /// The surface's unit normal over `(x, z)`, by central differences of the height.
    pub fn normal_at(&self, x: f32, z: f32, t: f64) -> [f32; 3] {
        let e = 0.1;
        let dx = (self.height_at(x + e, z, t) - self.height_at(x - e, z, t)) / (2.0 * e);
        let dz = (self.height_at(x, z + e, t) - self.height_at(x, z - e, t)) / (2.0 * e);
        let length = libm::sqrtf(dx * dx + 1.0 + dz * dz);
        [-dx / length, 1.0 / length, -dz / length]
    }

    /// The water's velocity at the surface point that starts at `(x, z)`.
    pub fn velocity(&self, x: f32, z: f32, t: f64) -> [f32; 3] {
        let mut v = [0.0f32; 3];
        for wave in &self.waves {
            let theta = Self::phase(wave, x, z, t);
            let (s, c) = (libm::sinf(theta), libm::cosf(theta));
            // d/dt of the displacement: θ falls at ω.
            let horizontal = wave.steepness * wave.amplitude * wave.omega * s;
            v[0] += horizontal * wave.direction[0];
            v[1] -= wave.amplitude * wave.omega * c;
            v[2] += horizontal * wave.direction[1];
        }
        v
    }

    /// The significant wave height (four times the surface's standard deviation).
    pub fn significant_height(&self) -> f32 {
        let variance: f32 = self
            .waves
            .iter()
            .map(|w| w.amplitude * w.amplitude * 0.5)
            .sum();
        4.0 * libm::sqrtf(variance)
    }

    /// A hash of the surface at one moment over a grid, for determinism checks.
    pub fn hash_at(&self, t: f64, extent: f32, samples: u32) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for i in 0..samples {
            for j in 0..samples {
                let x = (i as f32 / samples as f32 - 0.5) * extent;
                let z = (j as f32 / samples as f32 - 0.5) * extent;
                for b in self.height_at(x, z, t).to_bits().to_le_bytes() {
                    h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_wind_makes_bigger_waves() {
        let calm = Waves::from_settings(&WaveSettings {
            wind_speed: 4.0,
            ..Default::default()
        });
        let storm = Waves::from_settings(&WaveSettings {
            wind_speed: 18.0,
            ..Default::default()
        });
        let (c, s) = (calm.significant_height(), storm.significant_height());
        assert!(s > 3.0 * c, "{c} {s}");
        // A fully developed sea at 10 m/s has a significant height of about two metres.
        let fresh = Waves::from_settings(&WaveSettings {
            wind_speed: 10.0,
            ..Default::default()
        });
        let hs = fresh.significant_height();
        assert!((1.0..4.0).contains(&hs), "{hs}");
        assert!(
            Waves::from_settings(&WaveSettings {
                wind_speed: 0.0,
                ..Default::default()
            })
            .waves
            .is_empty()
        );
    }

    #[test]
    fn the_height_query_finds_the_displaced_surface() {
        let waves = Waves::from_settings(&WaveSettings {
            wind_speed: 12.0,
            choppiness: 0.9,
            ..Default::default()
        });
        for (x, z) in [(0.0, 0.0), (13.5, -7.25), (-40.0, 22.0)] {
            let t = 3.5;
            let h = waves.height_at(x, z, t);
            // Find the undisplaced point by brute force near (x, z) and compare.
            let mut best = (f32::MAX, 0.0);
            for i in -60..=60 {
                for j in -60..=60 {
                    let (px, pz) = (x + i as f32 * 0.1, z + j as f32 * 0.1);
                    let d = waves.displacement(px, pz, t);
                    let miss = (px + d[0] - x).abs() + (pz + d[2] - z).abs();
                    if miss < best.0 {
                        best = (miss, d[1]);
                    }
                }
            }
            assert!((h - best.1).abs() < 0.08, "({x}, {z}): {h} vs {}", best.1);
        }
    }

    #[test]
    fn the_surface_is_the_same_every_run_and_moves_with_time() {
        let settings = WaveSettings {
            wind_speed: 9.0,
            seed: 4,
            ..Default::default()
        };
        let a = Waves::from_settings(&settings);
        let b = Waves::from_settings(&settings);
        assert_eq!(a.hash_at(12.5, 200.0, 16), b.hash_at(12.5, 200.0, 16));
        assert_ne!(a.hash_at(12.5, 200.0, 16), a.hash_at(13.0, 200.0, 16));
        let other = Waves::from_settings(&WaveSettings {
            seed: 5,
            ..settings
        });
        assert_ne!(a.hash_at(12.5, 200.0, 16), other.hash_at(12.5, 200.0, 16));
        // Hours in, the phase still holds its precision.
        let late = a.height_at(10.0, 10.0, 36_000.0);
        assert!(late.is_finite() && late.abs() < 5.0);
    }

    #[test]
    fn scaling_swells_the_same_sea() {
        let waves = Waves::from_settings(&WaveSettings {
            wind_speed: 8.0,
            choppiness: 0.9,
            ..Default::default()
        });
        let double = waves.scaled(2.0);
        let hs = waves.significant_height();
        assert!((double.significant_height() - 2.0 * hs).abs() < 1e-3 * hs);
        // The crests still do not loop: the sum of Q k a stays the choppiness.
        let fold: f32 = double
            .waves
            .iter()
            .map(|w| w.steepness * w.k * w.amplitude)
            .sum();
        assert!(fold <= 0.9 + 1e-4, "{fold}");
        // Calm is flat; the same waves at one are the same waves.
        assert_eq!(waves.scaled(0.0).height_at(3.0, 4.0, 2.0), 0.0);
        assert_eq!(waves.scaled(1.0), waves);
    }
}
