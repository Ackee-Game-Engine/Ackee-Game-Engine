//! Deterministic value noise, in 3D for skin detail and in 2D for weaves and strands.
//!
//! Everything here is integer hashing with a fixed seed, so a map generated on one machine is
//! the map generated on every other. Nothing reads the clock and nothing draws from a random
//! source, which is what lets "bake character" promise the same bytes twice.
//!
//! Adapted from `crates/ackee_engine/examples/make_character_assets/noise.rs`, this
//! repository's own code.

use glam::Vec3;

fn hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h & 0xff_ffff) as f32 / 16_777_215.0
}

fn fade(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in [0, 1] on a unit lattice.
pub fn noise3(p: Vec3, seed: u32) -> f32 {
    let base = p.floor();
    let f = p - base;
    let (x, y, z) = (base.x as i32, base.y as i32, base.z as i32);
    let (fx, fy, fz) = (fade(f.x), fade(f.y), fade(f.z));
    let mut value = 0.0;
    for (dz, wz) in [(0, 1.0 - fz), (1, fz)] {
        for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
            for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                value += hash(x + dx, y + dy, z + dz, seed) * wx * wy * wz;
            }
        }
    }
    value
}

/// Value noise in [0, 1] on a 2D lattice.
pub fn noise2(x: f32, y: f32, seed: u32) -> f32 {
    noise3(Vec3::new(x, y, 0.5), seed)
}

/// Sums octaves of [`noise3`], each half the amplitude and twice the frequency of the last.
pub fn fbm3(p: Vec3, octaves: u32, seed: u32) -> f32 {
    let mut value = 0.0;
    let mut amplitude = 1.0;
    let mut total = 0.0;
    let mut frequency = 1.0;
    for octave in 0..octaves {
        value += noise3(p * frequency, seed + octave * 37) * amplitude;
        total += amplitude;
        amplitude *= 0.5;
        frequency *= 2.03;
    }
    value / total
}

/// Cell noise: the distance to the nearest of one point per cell, in [0, 1]. Pores come from
/// this, and so does the weave of a cloth.
///
/// The lattice wraps every `period` cells: the cell a point is hashed from is taken modulo
/// `period` while the distance is measured where the cell really is, so the field repeats
/// exactly and a map built from it can be tiled with no seam to find.
pub fn cells2(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let p = Vec3::new(x, y, 0.0);
    let base = p.floor();
    let mut nearest = f32::MAX;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cell = base + Vec3::new(dx as f32, dy as f32, 0.0);
            let (cx, cy) = (cell.x as i32, cell.y as i32);
            let point = cell
                + Vec3::new(
                    wrapped(cx, cy, period, seed),
                    wrapped(cx, cy, period, seed ^ 0x51ed_270b),
                    0.0,
                );
            nearest = nearest.min(p.distance_squared(point));
        }
    }
    nearest.sqrt().min(1.0)
}

/// Value noise on a lattice that wraps every `period`, the companion of [`cells2`].
pub fn noise2_tiling(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let (bx, by) = (x.floor(), y.floor());
    let (fx, fy) = (fade(x - bx), fade(y - by));
    let (xi, yi) = (bx as i32, by as i32);
    let mut value = 0.0;
    for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
        for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
            value += wrapped(xi + dx, yi + dy, period, seed) * wx * wy;
        }
    }
    value
}

fn wrapped(x: i32, y: i32, period: i32, seed: u32) -> f32 {
    let period = period.max(1);
    hash(x.rem_euclid(period), y.rem_euclid(period), 0, seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_stays_inside_its_range_and_repeats() {
        for i in 0..64 {
            let p = Vec3::splat(i as f32 * 0.37);
            let value = fbm3(p, 4, 7);
            assert!((0.0..=1.0).contains(&value), "{value}");
            assert_eq!(value, fbm3(p, 4, 7));
            let cell = cells2(p.x, p.y, 8, 3);
            assert!((0.0..=1.0).contains(&cell), "{cell}");
        }
    }

    #[test]
    fn the_wrapping_lattices_meet_themselves_exactly_a_period_later() {
        for i in 0..32 {
            let x = i as f32 * 0.19;
            let y = 3.0 - i as f32 * 0.07;
            // A period along, the field is the same to the last place a float can carry it
            // across the rounding that adding eight to a coordinate costs.
            let same = |a: f32, b: f32| assert!((a - b).abs() < 1e-6, "{a} {b}");
            same(cells2(x, y, 8, 5), cells2(x + 8.0, y, 8, 5));
            same(cells2(x, y, 8, 5), cells2(x, y + 8.0, 8, 5));
            same(noise2_tiling(x, y, 8, 5), noise2_tiling(x + 8.0, y, 8, 5));
            same(noise2_tiling(x, y, 8, 5), noise2_tiling(x, y + 8.0, 8, 5));
        }
    }
}
