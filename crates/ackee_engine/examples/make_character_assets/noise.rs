//! Deterministic value noise, in 3D for surface detail and in 2D for weaves and strands.
//! Everything here is integer hashing, so the maps come out the same on every machine.

use ackee_engine::core::math::Vec3;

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

/// Cell noise: the distance to the nearest of one point per cell, in [0, 1]. Pores and the
/// grain of leather come from this.
pub fn cells3(p: Vec3, seed: u32) -> f32 {
    let base = p.floor();
    let mut nearest = f32::MAX;
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let cell = base + Vec3::new(dx as f32, dy as f32, dz as f32);
                let (x, y, z) = (cell.x as i32, cell.y as i32, cell.z as i32);
                let point = cell
                    + Vec3::new(
                        hash(x, y, z, seed),
                        hash(x, y, z, seed ^ 0x51ed_270b),
                        hash(x, y, z, seed ^ 0x1b56_c4e9),
                    );
                nearest = nearest.min(p.distance_squared(point));
            }
        }
    }
    nearest.sqrt().min(1.0)
}
