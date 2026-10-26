//! The FFT ocean's spectrum (Phase 52b): the short waves the renderer adds over an ocean on the
//! Full tier, by Tessendorf's method.
//!
//! The authoritative surface is the sum of Gerstner waves in [`crate::waves`]: it holds the
//! JONSWAP spectrum's energy from half its peak frequency to four times it, which is the swell a
//! boat rides. The spectrum goes on above that band. Its tail is waves from a few metres down to
//! centimetres, centimetres high, that give the sea its texture, its sparkle and its foam. The
//! renderer draws that tail on the GPU in [`CASCADES`] tiles of [`FFT_SIZE`]² points, each tile
//! holding one band of wavenumbers so no wave is counted twice, and adds it to the Gerstner
//! surface.
//!
//! It is visual only: no query, no buoyancy and no report reads it. That is why it may live on
//! the GPU and why only the Full tier draws it.
//!
//! What is computed here, on the CPU and the same on every machine, is each tile's starting
//! spectrum `h0(k)`: a complex Gaussian amplitude per grid wavevector drawn from the seed, scaled
//! by the directional JONSWAP density. The GPU moves it to the frame's time and transforms it.
//! [`Spectrum::heights`] is the reference the GPU is held to, and what the statistics tests read.

use crate::waves::{G, WaveSettings, jonswap, peak_frequency};

/// Points along each side of a cascade's tile.
pub const FFT_SIZE: usize = 128;
/// How many tiles the tail is drawn in.
pub const CASCADES: usize = 3;
/// The FFT's sea repeats after this many seconds: each wave's frequency is rounded down to a
/// multiple of 2π over it, so the time the GPU's f32 evolves the spectrum by stays small and keeps
/// its precision however long a session runs.
pub const REPEAT: f64 = 256.0;
/// The first cascade's tile is this many of its longest waves across, so the band's lower edge
/// falls on the twelfth grid point rather than the first few, where directions are coarse.
const FIRST_TILE: f32 = 12.0;
/// Each cascade's tile is this many times smaller than the one before. Not a whole number, so the
/// tiles of different cascades never repeat in step.
const TILE_RATIO: f32 = 4.7;

/// One tile of the FFT sea.
#[derive(Debug, Clone, PartialEq)]
pub struct Cascade {
    /// Metres the tile spans; it repeats after that.
    pub size: f32,
    /// The band of wavenumbers it holds, radians per metre, from `low` (inclusive) to `high`.
    pub low: f32,
    pub high: f32,
    /// The starting amplitude `h0(k)` at each grid point, row by row (`z` rows of `x`). Grid
    /// index `n` is the wavenumber `2π n / size`, with `n ≥ FFT_SIZE / 2` standing for
    /// `n − FFT_SIZE`.
    pub h0: Vec<[f32; 2]>,
    /// The angular frequency at each grid point, rounded down to a multiple of `2π / REPEAT`.
    pub omega: Vec<f32>,
}

/// The FFT sea for a set of waves: its cascades and how choppy it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spectrum {
    pub cascades: Vec<Cascade>,
    /// The horizontal displacement's scale, the Gerstner waves' choppiness.
    pub choppiness: f32,
}

/// The cos^p spreading exponent for a [`WaveSettings::spread`]: 2 for a half circle, narrower
/// as the spread falls.
fn spreading_exponent(spread: f32) -> f32 {
    (2.0 / (spread.clamp(0.0, 1.0).max(0.18)).powi(2)).min(64.0)
}

/// The integral of cos^p over a half circle, by the midpoint rule.
fn spreading_norm(p: f32) -> f32 {
    let steps = 1024;
    let h = std::f32::consts::PI / steps as f32;
    (0..steps)
        .map(|i| {
            let theta = -std::f32::consts::FRAC_PI_2 + (i as f32 + 0.5) * h;
            libm::powf(libm::cosf(theta), p) * h
        })
        .sum()
}

/// The directional wavenumber density `Ψ(kx, kz)` of a set of waves: the JONSWAP frequency
/// spectrum carried into wavenumbers by the deep-water dispersion `ω² = g k`, spread by cos^p
/// round the waves' direction (none against it). Its integral over the plane is the variance.
#[derive(Debug, Clone, Copy)]
struct Density {
    wind: f32,
    fetch: f32,
    direction: [f32; 2],
    exponent: f32,
    norm: f32,
}

impl Density {
    fn new(settings: &WaveSettings) -> Self {
        let angle = settings.direction.to_radians();
        let exponent = spreading_exponent(settings.spread);
        Self {
            wind: settings.wind_speed,
            fetch: settings.fetch,
            direction: [libm::cosf(angle), libm::sinf(angle)],
            exponent,
            norm: spreading_norm(exponent),
        }
    }

    fn at(&self, kx: f32, kz: f32) -> f32 {
        let k = libm::sqrtf(kx * kx + kz * kz);
        if k <= 0.0 {
            return 0.0;
        }
        let along = (kx * self.direction[0] + kz * self.direction[1]) / k;
        if along <= 0.0 {
            return 0.0;
        }
        let omega = libm::sqrtf(G * k);
        let d_omega_dk = G / (2.0 * omega);
        let spreading = libm::powf(along, self.exponent) / self.norm;
        jonswap(omega, self.wind, self.fetch) * d_omega_dk * spreading / k
    }
}

/// A hash of three words, for the Gaussian draws.
fn hash3(a: u32, b: u32, c: u32) -> u32 {
    crate::waves::hash(crate::waves::hash(a, b), c)
}

/// A uniform number in (0, 1].
fn uniform(h: u32) -> f32 {
    ((h >> 8) as f32 + 1.0) / 16_777_216.0
}

/// Two independent standard Gaussians (Box–Muller) for a grid point.
fn gaussians(seed: u32, cascade: u32, index: u32) -> [f32; 2] {
    let u1 = uniform(hash3(seed ^ 0x5EA5_0CE4, cascade, 2 * index));
    let u2 = uniform(hash3(seed ^ 0x5EA5_0CE4, cascade, 2 * index + 1));
    let r = libm::sqrtf(-2.0 * libm::logf(u1));
    let a = std::f32::consts::TAU * u2;
    [r * libm::cosf(a), r * libm::sinf(a)]
}

/// The signed wavenumber index of grid index `i`.
fn signed(i: usize) -> i32 {
    if i < FFT_SIZE / 2 {
        i as i32
    } else {
        i as i32 - FFT_SIZE as i32
    }
}

/// The grid index of the wavevector opposite grid index `i`.
fn opposite(i: usize) -> usize {
    (FFT_SIZE - i) % FFT_SIZE
}

impl Cascade {
    /// A tile `size` metres across holding the band `low..high` of `settings`' spectrum, its
    /// draws salted by `index`.
    fn new(
        settings: &WaveSettings,
        density: &Density,
        index: u32,
        size: f32,
        band: [f32; 2],
    ) -> Self {
        let n = FFT_SIZE;
        let dk = std::f32::consts::TAU / size;
        let step = std::f64::consts::TAU / REPEAT;
        let mut h0 = vec![[0.0f32; 2]; n * n];
        let mut omega = vec![0.0f32; n * n];
        for j in 0..n {
            for i in 0..n {
                let (kx, kz) = (signed(i) as f32 * dk, signed(j) as f32 * dk);
                let k = libm::sqrtf(kx * kx + kz * kz);
                let slot = j * n + i;
                omega[slot] = ((f64::from(libm::sqrtf(G * k)) / step).floor() * step) as f32;
                if k < band[0] || k >= band[1] {
                    continue;
                }
                // E|h0|² = ½ Ψ Δk², so the two terms of h(k, t) together carry Ψ Δk².
                let amplitude = 0.5 * libm::sqrtf(density.at(kx, kz)) * dk;
                let g = gaussians(settings.seed, index, slot as u32);
                h0[slot] = [g[0] * amplitude, g[1] * amplitude];
            }
        }
        Self {
            size,
            low: band[0],
            high: band[1],
            h0,
            omega,
        }
    }

    /// The variance the tile's grid is drawn to hold: its share of the density summed over the
    /// grid points in its band.
    pub fn expected_variance(&self, settings: &WaveSettings) -> f32 {
        let density = Density::new(settings);
        let dk = std::f32::consts::TAU / self.size;
        let mut sum = 0.0f64;
        for j in 0..FFT_SIZE {
            for i in 0..FFT_SIZE {
                let (kx, kz) = (signed(i) as f32 * dk, signed(j) as f32 * dk);
                let k = libm::sqrtf(kx * kx + kz * kz);
                if k >= self.low && k < self.high {
                    sum += f64::from(density.at(kx, kz) * dk * dk);
                }
            }
        }
        sum as f32
    }

    /// The spectrum moved to time `t` at each grid point: `h0(k) e^{−iωt} + conj(h0(−k)) e^{iωt}`,
    /// waves running along their wavevectors. Hermitian, so its transform is real.
    pub fn at_time(&self, t: f64) -> Vec<[f64; 2]> {
        let t = t.rem_euclid(REPEAT);
        let n = FFT_SIZE;
        let mut out = vec![[0.0f64; 2]; n * n];
        for j in 0..n {
            for i in 0..n {
                let slot = j * n + i;
                let minus = opposite(j) * n + opposite(i);
                let phase = f64::from(self.omega[slot]) * t;
                let (s, c) = phase.sin_cos();
                let a = self.h0[slot].map(f64::from);
                let b = self.h0[minus].map(f64::from);
                // a e^{-iφ} + conj(b) e^{iφ}
                out[slot] = [
                    a[0] * c + a[1] * s + b[0] * c + b[1] * s,
                    a[1] * c - a[0] * s + b[0] * s - b[1] * c,
                ];
            }
        }
        out
    }

    /// The tile's surface heights at time `t`, row by row: the reference the GPU's transform is
    /// held to, in f64.
    pub fn heights(&self, t: f64) -> Vec<f32> {
        let mut field = self.at_time(t);
        inverse_fft_2d(&mut field, FFT_SIZE);
        field.iter().map(|c| c[0] as f32).collect()
    }
}

impl Spectrum {
    /// The tail of `settings`' spectrum above its Gerstner waves, in [`CASCADES`] tiles. Empty
    /// for still water.
    pub fn for_waves(settings: &WaveSettings) -> Self {
        if settings.wind_speed <= 0.0 {
            return Self::default();
        }
        let top = 4.0 * peak_frequency(settings.wind_speed, settings.fetch);
        let k_top = top * top / G;
        let first = FIRST_TILE * std::f32::consts::TAU / k_top;
        let mut tiles = Vec::with_capacity(CASCADES);
        for i in 0..CASCADES {
            let size = first / TILE_RATIO.powi(i as i32);
            let low = k_top * TILE_RATIO.powi(i as i32);
            let high = if i + 1 < CASCADES {
                low * TILE_RATIO
            } else {
                // Just short of the tile's Nyquist wavenumber along an axis.
                0.95 * std::f32::consts::PI * FFT_SIZE as f32 / size
            };
            tiles.push((size, [low, high]));
        }
        Self::with_tiles(settings, &tiles)
    }

    /// The spectrum of `settings` in tiles of the given sizes and bands, `(metres, [low, high))`.
    pub fn with_tiles(settings: &WaveSettings, tiles: &[(f32, [f32; 2])]) -> Self {
        let density = Density::new(settings);
        Self {
            cascades: tiles
                .iter()
                .enumerate()
                .map(|(i, (size, band))| Cascade::new(settings, &density, i as u32, *size, *band))
                .collect(),
            choppiness: settings.choppiness.clamp(0.0, 1.0),
        }
    }

    /// The wavenumber where the Gerstner waves stop and the FFT begins, rad/m; zero without one.
    pub fn start(&self) -> f32 {
        self.cascades.first().map_or(0.0, |c| c.low)
    }
}

/// The variance of `settings`' spectrum between two wavenumbers, by integrating the frequency
/// spectrum: what a band carries before any grid samples it.
pub fn band_variance(settings: &WaveSettings, low: f32, high: f32) -> f32 {
    let (w0, w1) = (
        libm::sqrtf(G * low.max(0.0)),
        libm::sqrtf(G * high.max(0.0)),
    );
    if w1 <= w0 {
        return 0.0;
    }
    // Midpoint rule on a log scale: the spectrum spans decades.
    let steps = 4096;
    let ratio = (w1 / w0.max(1e-4)).ln();
    let mut sum = 0.0f64;
    for i in 0..steps {
        let a = w0.max(1e-4) * (ratio * i as f32 / steps as f32).exp();
        let b = w0.max(1e-4) * (ratio * (i + 1) as f32 / steps as f32).exp();
        let mid = 0.5 * (a + b);
        sum += f64::from(jonswap(mid, settings.wind_speed, settings.fetch) * (b - a));
    }
    sum as f32
}

/// The forward or inverse transform of one row in place, radix 2: `sign` −1 forward, +1
/// inverse, unnormalised.
fn fft_1d(data: &mut [[f64; 2]], sign: f64) {
    let n = data.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            data.swap(i, j);
        }
    }
    let mut length = 2;
    while length <= n {
        let angle = sign * std::f64::consts::TAU / length as f64;
        for start in (0..n).step_by(length) {
            for k in 0..length / 2 {
                let (s, c) = (angle * k as f64).sin_cos();
                let a = data[start + k];
                let b = data[start + k + length / 2];
                let t = [b[0] * c - b[1] * s, b[0] * s + b[1] * c];
                data[start + k] = [a[0] + t[0], a[1] + t[1]];
                data[start + k + length / 2] = [a[0] - t[0], a[1] - t[1]];
            }
        }
        length <<= 1;
    }
}

fn fft_2d(data: &mut [[f64; 2]], n: usize, sign: f64) {
    for row in data.chunks_mut(n) {
        fft_1d(row, sign);
    }
    let mut column = vec![[0.0f64; 2]; n];
    for i in 0..n {
        for j in 0..n {
            column[j] = data[j * n + i];
        }
        fft_1d(&mut column, sign);
        for j in 0..n {
            data[j * n + i] = column[j];
        }
    }
}

/// `f(x) = Σ F(k) e^{ik·x}` over an `n`×`n` grid, in place.
pub fn inverse_fft_2d(data: &mut [[f64; 2]], n: usize) {
    fft_2d(data, n, 1.0);
}

/// `F(k) = Σ f(x) e^{−ik·x}` over an `n`×`n` grid, in place (unnormalised).
pub fn forward_fft_2d(data: &mut [[f64; 2]], n: usize) {
    fft_2d(data, n, -1.0);
}

/// The wavelength holding the most energy in a field of heights over a tile `size` metres
/// across: its power spectrum summed over rings of whole grid wavenumbers, the ring with the
/// most taken.
pub fn dominant_wavelength(heights: &[f32], size: f32) -> f32 {
    let n = (heights.len() as f64).sqrt() as usize;
    let mut data: Vec<[f64; 2]> = heights.iter().map(|&h| [f64::from(h), 0.0]).collect();
    forward_fft_2d(&mut data, n);
    let mut rings = vec![0.0f64; n];
    for j in 0..n {
        for i in 0..n {
            let (a, b) = (signed(i) as f64, signed(j) as f64);
            let ring = (a * a + b * b).sqrt().round() as usize;
            if ring > 0 && ring < n {
                let c = data[j * n + i];
                rings[ring] += c[0] * c[0] + c[1] * c[1];
            }
        }
    }
    let best = (1..n)
        .max_by(|&a, &b| rings[a].total_cmp(&rings[b]))
        .unwrap_or(1);
    size / best as f32
}

/// The variance of a field.
pub fn variance(values: &[f32]) -> f32 {
    let n = values.len().max(1) as f64;
    let mean = values.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    (values
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum::<f64>()
        / n) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(seed: u32) -> WaveSettings {
        WaveSettings {
            wind_speed: 10.0,
            seed,
            ..Default::default()
        }
    }

    /// One tile twenty peak wavelengths across holding the whole spectrum up to its Nyquist.
    fn whole(settings: &WaveSettings) -> (Spectrum, f32) {
        let peak = peak_frequency(settings.wind_speed, settings.fetch);
        let wavelength = std::f32::consts::TAU * G / (peak * peak);
        let size = 20.0 * wavelength;
        let nyquist = std::f32::consts::PI * FFT_SIZE as f32 / size;
        (
            Spectrum::with_tiles(settings, &[(size, [1e-6, 0.95 * nyquist])]),
            wavelength,
        )
    }

    #[test]
    fn the_ffts_variance_is_the_spectrums() {
        // Over eight seas, the heights' variance is what the grid was drawn to hold.
        let (mut realised, mut expected) = (0.0, 0.0);
        for seed in 0..8 {
            let settings = fresh(seed);
            let (spectrum, _) = whole(&settings);
            let tile = &spectrum.cascades[0];
            realised += variance(&tile.heights(17.5));
            expected += tile.expected_variance(&settings);
        }
        let ratio = realised / expected;
        assert!((0.9..1.1).contains(&ratio), "{realised} vs {expected}");
        // And the grid holds what the spectrum carries in its band.
        let settings = fresh(0);
        let (spectrum, _) = whole(&settings);
        let tile = &spectrum.cascades[0];
        let band = band_variance(&settings, tile.low, tile.high);
        let grid = tile.expected_variance(&settings);
        assert!((grid / band - 1.0).abs() < 0.15, "{grid} vs {band}");
    }

    #[test]
    fn the_ffts_dominant_wavelength_is_the_spectrums_peak() {
        for seed in [1, 2, 3] {
            let settings = fresh(seed);
            let (spectrum, peak) = whole(&settings);
            let tile = &spectrum.cascades[0];
            let found = dominant_wavelength(&tile.heights(40.0), tile.size);
            assert!(
                (found / peak - 1.0).abs() < 0.15,
                "seed {seed}: {found} m against the spectrum's {peak} m"
            );
        }
    }

    #[test]
    fn the_cascades_carry_the_tail_above_the_gerstner_waves_once() {
        let settings = WaveSettings {
            wind_speed: 12.0,
            ..Default::default()
        };
        let spectrum = Spectrum::for_waves(&settings);
        assert_eq!(spectrum.cascades.len(), CASCADES);
        // Where the Gerstner band stops, the first tile starts; each tile starts where the last
        // one stopped, and every band lies under its tile's Nyquist wavenumber.
        let top = 4.0 * peak_frequency(12.0, settings.fetch);
        assert!((spectrum.start() - top * top / G).abs() < 1e-4);
        for pair in spectrum.cascades.windows(2) {
            assert_eq!(pair[0].high, pair[1].low);
            assert!(pair[0].size > pair[1].size);
        }
        for tile in &spectrum.cascades {
            let nyquist = std::f32::consts::PI * FFT_SIZE as f32 / tile.size;
            assert!(tile.high < nyquist, "{} {}", tile.high, nyquist);
        }
        // The tail is centimetres high: what is drawn over the swell gameplay floats on.
        let total: f32 = spectrum
            .cascades
            .iter()
            .map(|c| c.expected_variance(&settings))
            .sum();
        let tail = 4.0 * total.sqrt();
        assert!(
            (0.02..0.4).contains(&tail),
            "the tail's significant height {tail}"
        );
        // Still water has no tail.
        assert!(
            Spectrum::for_waves(&WaveSettings {
                wind_speed: 0.0,
                ..Default::default()
            })
            .cascades
            .is_empty()
        );
    }

    #[test]
    fn a_tile_is_the_same_every_run_and_repeats_in_time() {
        let settings = fresh(7);
        let a = Spectrum::for_waves(&settings);
        let b = Spectrum::for_waves(&settings);
        assert_eq!(a, b);
        let tile = &a.cascades[1];
        assert_eq!(tile.heights(3.25), tile.heights(3.25 + REPEAT));
        assert_ne!(tile.heights(3.25), tile.heights(3.5));
        assert_ne!(a, Spectrum::for_waves(&fresh(8)));
    }

    #[test]
    fn the_transforms_undo_each_other() {
        let n = 16;
        let original: Vec<[f64; 2]> = (0..n * n)
            .map(|i| [(i as f64 * 0.37).sin(), (i as f64 * 0.11).cos()])
            .collect();
        let mut data = original.clone();
        forward_fft_2d(&mut data, n);
        inverse_fft_2d(&mut data, n);
        for (a, b) in data.iter().zip(&original) {
            assert!((a[0] / (n * n) as f64 - b[0]).abs() < 1e-9);
            assert!((a[1] / (n * n) as f64 - b[1]).abs() < 1e-9);
        }
    }
}
