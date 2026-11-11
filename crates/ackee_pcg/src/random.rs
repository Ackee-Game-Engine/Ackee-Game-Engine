//! Seeds, keys, draws and noise, in integer operations and IEEE-754 single precision with every
//! operation in a fixed order, so the same graph and seed give the same bits on every machine.
//! The GPU kernels ([`crate::gpu`]) do exactly these operations, the floats in
//! `ackee_gpu_jobs::SOFT_F32`'s exact arithmetic.
//!
//! Nothing here uses a platform maths function: the noise needs only the four operations and
//! `floor`, and the samplers that turn by an angle use `libm`.

/// A 32-bit integer mix (lowbias32, Chris Wellons): every input bit reaches every output bit.
pub fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

/// Two words into one.
pub fn combine(a: u32, b: u32) -> u32 {
    mix(a ^ mix(b).wrapping_add(0x9e37_79b9))
}

/// A node's salt: an FNV-1a hash of its id, so a node's draws stay its own when nodes are added
/// to the graph, removed from it or put in another order.
pub fn salt(id: &str) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for byte in id.bytes() {
        h ^= u32::from(byte);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// A cell's seed from the graph's seed and its coordinates.
pub fn cell_seed(seed: u32, cell: (i32, i32)) -> u32 {
    combine(combine(seed, cell.0 as u32), cell.1 as u32)
}

/// A point's key: which source made it (its salt), where (a seed, usually the cell's) and which
/// of its points it is. Keys name points for hand edits (`crate::edits`) and seed each point's
/// own draws, so a point keeps its yaw and scale when points around it come and go.
pub fn key(salt: u32, seed: u32, index: u32) -> u64 {
    let lo = combine(combine(seed, salt), index);
    let hi = combine(lo, salt ^ 0x68e3_1da4);
    (u64::from(hi) << 32) | u64::from(lo)
}

/// A point made from another (a copy, a loop's iteration): its own key, as stable as the first.
pub fn derive(parent: u64, salt: u32, index: u32) -> u64 {
    let (lo, hi) = (parent as u32, (parent >> 32) as u32);
    let lo = combine(combine(lo, salt), index);
    let hi = combine(hi ^ lo, salt);
    (u64::from(hi) << 32) | u64::from(lo)
}

/// The `n`th draw, 0 to 1 (never 1), of the point `key` at a node (`salt`) of a graph run with
/// `seed`. Exact: 24 bits over 2²⁴.
pub fn draw(key: u64, seed: u32, salt: u32, n: u32) -> f32 {
    let (lo, hi) = (key as u32, (key >> 32) as u32);
    let h = combine(
        combine(lo, hi ^ combine(seed, salt)),
        n.wrapping_mul(0x27d4_eb2d),
    );
    unit(h)
}

/// The top 24 bits of a hash as a float from 0 to 1, exactly.
pub fn unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// A stream of draws for a sampler that needs a sequence (Poisson-disk sampling).
#[derive(Debug, Clone)]
pub struct Stream {
    seed: u32,
    n: u32,
}

impl Stream {
    pub fn new(seed: u32) -> Self {
        Self { seed, n: 0 }
    }

    pub fn next_unit(&mut self) -> f32 {
        self.n = self.n.wrapping_add(1);
        unit(combine(self.seed, self.n))
    }
}

/// The gradient directions of [`perlin`], as the GPU kernel's table is written from.
pub const GRADIENTS: [(f32, f32); 16] = {
    use std::f32::consts::FRAC_1_SQRT_2 as R;
    [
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
    ]
};

fn lattice(x: i32, y: i32, seed: u32) -> u32 {
    combine(combine(seed, x as u32), y as u32)
}

fn gradient(x: i32, y: i32, seed: u32) -> (f32, f32) {
    GRADIENTS[(lattice(x, y, seed) & 15) as usize]
}

fn fade(t: f32) -> f32 {
    let t3 = t * t * t;
    let inner = t * (t * 6.0 - 15.0) + 10.0;
    t3 * inner
}

/// Gradient noise at a point, about −1 to 1.
pub fn perlin(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let dot = |cx: i32, cy: i32, dx: f32, dy: f32| {
        let (gx, gy) = gradient(cx, cy, seed);
        gx * dx + gy * dy
    };
    let n00 = dot(ix, iy, fx, fy);
    let n10 = dot(ix.wrapping_add(1), iy, fx - 1.0, fy);
    let n01 = dot(ix, iy.wrapping_add(1), fx, fy - 1.0);
    let n11 = dot(ix.wrapping_add(1), iy.wrapping_add(1), fx - 1.0, fy - 1.0);
    let (u, v) = (fade(fx), fade(fy));
    let top = n00 + (n10 - n00) * u;
    let bottom = n01 + (n11 - n01) * u;
    (top + (bottom - top) * v) * std::f32::consts::SQRT_2
}

/// Fractal noise of `octaves` octaves (each twice the frequency and half the amplitude of the
/// last), from 0 to 1: `x` and `z` in metres, `scale` metres to a feature.
pub fn fbm01(x: f32, z: f32, scale: f32, octaves: u32, seed: u32) -> f32 {
    let (px, pz) = (x / scale, z / scale);
    let mut sum = 0.0f32;
    let mut amplitude = 1.0f32;
    let mut total = 0.0f32;
    let mut frequency = 1.0f32;
    for octave in 0..octaves.clamp(1, 8) {
        let n = perlin(
            px * frequency,
            pz * frequency,
            seed.wrapping_add(octave.wrapping_mul(7919)),
        );
        sum += n * amplitude;
        total += amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    let v = (sum / total) * 0.5 + 0.5;
    clamp01(v)
}

/// `v` held to 0..1, as the kernels do it (`v < 0 → 0`, then `v > 1 → 1`).
pub fn clamp01(v: f32) -> f32 {
    let v = if v < 0.0 { 0.0 } else { v };
    if v > 1.0 { 1.0 } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_are_spread_and_their_own() {
        let a: Vec<f32> = (0..1000).map(|i| draw(key(7, 3, i), 1, 2, 0)).collect();
        assert!(a.iter().all(|v| (0.0..1.0).contains(v)));
        let mean = a.iter().sum::<f32>() / a.len() as f32;
        assert!((mean - 0.5).abs() < 0.05, "{mean}");
        assert_ne!(draw(key(7, 3, 0), 1, 2, 0), draw(key(7, 3, 0), 1, 2, 1));
        assert_ne!(draw(key(7, 3, 0), 1, 2, 0), draw(key(7, 3, 0), 1, 3, 0));
        assert_ne!(key(1, 2, 3), derive(key(1, 2, 3), 4, 0));
    }

    #[test]
    fn noise_is_bounded_and_seeded() {
        let a: Vec<f32> = (0..200)
            .map(|i| fbm01(i as f32 * 3.7, i as f32 * 1.1, 40.0, 4, 9))
            .collect();
        assert!(a.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(a.iter().any(|&v| v < 0.4) && a.iter().any(|&v| v > 0.6));
        let b: Vec<f32> = (0..200)
            .map(|i| fbm01(i as f32 * 3.7, i as f32 * 1.1, 40.0, 4, 10))
            .collect();
        assert_ne!(a, b);
    }
}
