//! Seeded noise for terrain: gradient noise and its fractal sums, cellular (Worley) noise, and
//! curl. Hash-based and allocation-free, with every float operation in a fixed order, so a seed
//! gives the same field on every machine that computes floats the same way.

/// A 32-bit hash of a lattice point and a seed (a PCG-style mix).
fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

/// A unit gradient at a lattice point, from one of 16 directions.
fn gradient(x: i32, y: i32, seed: u32) -> (f32, f32) {
    use std::f32::consts::FRAC_1_SQRT_2 as R;
    const DIRECTIONS: [(f32, f32); 16] = [
        (1.0, 0.0),
        (0.923_879_5, 0.382_683_4),
        (R, R),
        (0.382_683_4, 0.923_879_5),
        (0.0, 1.0),
        (-0.382_683_4, 0.923_879_5),
        (-R, R),
        (-0.923_879_5, 0.382_683_4),
        (-1.0, 0.0),
        (-0.923_879_5, -0.382_683_4),
        (-R, -R),
        (-0.382_683_4, -0.923_879_5),
        (0.0, -1.0),
        (0.382_683_4, -0.923_879_5),
        (R, -R),
        (0.923_879_5, -0.382_683_4),
    ];
    DIRECTIONS[(hash(x, y, seed) & 15) as usize]
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Gradient (Perlin) noise at a point, about -1 to 1.
pub fn perlin(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let dot = |cx: i32, cy: i32, dx: f32, dy: f32| {
        let (gx, gy) = gradient(cx, cy, seed);
        gx * dx + gy * dy
    };
    let n00 = dot(ix, iy, fx, fy);
    let n10 = dot(ix + 1, iy, fx - 1.0, fy);
    let n01 = dot(ix, iy + 1, fx, fy - 1.0);
    let n11 = dot(ix + 1, iy + 1, fx - 1.0, fy - 1.0);
    let (u, v) = (fade(fx), fade(fy));
    let top = n00 + (n10 - n00) * u;
    let bottom = n01 + (n11 - n01) * u;
    (top + (bottom - top) * v) * std::f32::consts::SQRT_2
}

/// How a fractal sum is shaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fractal {
    /// Plain fractal Brownian motion: about -1 to 1.
    Fbm,
    /// Ridged multifractal: sharp crests, 0 to about 1.
    Ridged,
    /// Billowed: rounded hills, 0 to about 1.
    Billow,
}

/// A fractal sum of `octaves` of gradient noise, each `lacunarity` times the frequency and
/// `gain` times the amplitude of the last, normalized by the amplitudes' sum.
pub fn fractal(
    kind: Fractal,
    x: f32,
    y: f32,
    seed: u32,
    octaves: u32,
    lacunarity: f32,
    gain: f32,
) -> f32 {
    let mut sum = 0.0;
    let mut amplitude = 1.0;
    let mut total = 0.0;
    let mut frequency = 1.0;
    let mut weight = 1.0f32;
    for octave in 0..octaves.max(1) {
        let n = perlin(
            x * frequency,
            y * frequency,
            seed.wrapping_add(octave * 7919),
        );
        let value = match kind {
            Fractal::Fbm => n,
            Fractal::Billow => n.abs(),
            Fractal::Ridged => {
                // Musgrave's ridged multifractal: each octave weighted by the last's ridge.
                let ridge = 1.0 - n.abs();
                let ridge = ridge * ridge;
                let weighted = ridge * weight;
                weight = (ridge * 2.0).clamp(0.0, 1.0);
                weighted
            }
        };
        sum += value * amplitude;
        total += amplitude;
        amplitude *= gain;
        frequency *= lacunarity;
    }
    sum / total.max(1e-6)
}

/// Cellular (Worley) noise: the distance to the nearest of one jittered point a cell, 0 to
/// about 1.
pub fn worley(x: f32, y: f32, seed: u32, jitter: f32) -> f32 {
    let (cx, cy) = (x.floor() as i32, y.floor() as i32);
    let mut nearest = f32::MAX;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (px, py) = (cx + dx, cy + dy);
            let h = hash(px, py, seed);
            let jx = (h & 0xffff) as f32 / 65535.0;
            let jy = (h >> 16) as f32 / 65535.0;
            let fx = px as f32 + 0.5 + (jx - 0.5) * jitter;
            let fy = py as f32 + 0.5 + (jy - 0.5) * jitter;
            let d = ((fx - x) * (fx - x) + (fy - y) * (fy - y)).sqrt();
            nearest = nearest.min(d);
        }
    }
    (nearest / 1.5).min(1.0)
}

/// A divergence-free displacement: the curl of a gradient noise potential, by central
/// differences. What a curl warp pushes points by.
pub fn curl(x: f32, y: f32, seed: u32) -> (f32, f32) {
    let e = 1e-2;
    let dpdy = (perlin(x, y + e, seed) - perlin(x, y - e, seed)) / (2.0 * e);
    let dpdx = (perlin(x + e, y, seed) - perlin(x - e, y, seed)) / (2.0 * e);
    (dpdy, -dpdx)
}

/// A uniform float in 0..1 from a hash of three integers: what scattering and droplets draw
/// from, so a cell's choices depend on the cell alone.
pub fn uniform(a: i32, b: i32, seed: u32) -> f32 {
    (hash(a, b, seed) >> 8) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_deterministic_bounded_and_seeded() {
        let a: Vec<f32> = (0..100)
            .map(|i| perlin(i as f32 * 0.37, i as f32 * 0.11, 7))
            .collect();
        let b: Vec<f32> = (0..100)
            .map(|i| perlin(i as f32 * 0.37, i as f32 * 0.11, 7))
            .collect();
        assert_eq!(a, b);
        let c: Vec<f32> = (0..100)
            .map(|i| perlin(i as f32 * 0.37, i as f32 * 0.11, 8))
            .collect();
        assert_ne!(a, c);
        for i in 0..2000 {
            let (x, y) = (i as f32 * 0.173, i as f32 * 0.291);
            assert!(perlin(x, y, 1).abs() <= 1.0 + 1e-4);
            let r = fractal(Fractal::Ridged, x, y, 1, 5, 2.0, 0.5);
            assert!((-1e-4..=1.0 + 1e-4).contains(&r), "{r}");
            assert!((0.0..=1.0).contains(&worley(x, y, 1, 1.0)));
        }
        // On a lattice point gradient noise is zero.
        assert_eq!(perlin(3.0, 4.0, 9), 0.0);
    }
}
