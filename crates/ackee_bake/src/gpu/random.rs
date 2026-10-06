//! SplitMix64 on pairs of 32-bit words: the arithmetic `bake.wgsl` does, in Rust, so it can be
//! held to [`crate::tracer`]'s generator without a GPU.
//!
//! WGSL has no 64-bit integers. Every step of SplitMix64 is an add, a shift, an xor or a
//! wrapping multiply, and each of those is a few 32-bit operations on a (low, high) pair; the
//! one that needs care is the multiply, whose 32 x 32 -> 64 bit products are built from four
//! 16-bit ones because WGSL has no high-word multiply either. These functions are written
//! operation for operation as the shader writes them, so a test here is a test of the shader's
//! arithmetic (and `tests/gpu.rs` reads the shader's own draws back to close the loop).
//!
//! Only the seeds are needed outside the tests; the rest is the shader's arithmetic kept here
//! to be tested.
#![cfg_attr(not(test), allow(dead_code))]

/// A 64-bit value as WGSL holds it: (low word, high word).
pub(crate) type Pair = (u32, u32);

pub(crate) fn split(value: u64) -> Pair {
    (value as u32, (value >> 32) as u32)
}

/// `a * b`, all 64 bits of it.
fn mul_wide(a: u32, b: u32) -> Pair {
    let (a0, a1) = (a & 0xffff, a >> 16);
    let (b0, b1) = (b & 0xffff, b >> 16);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let middle = p01.wrapping_add(p10);
    let middle_carry = if middle < p01 { 0x10000 } else { 0 };
    let lo = p00.wrapping_add(middle << 16);
    let lo_carry = u32::from(lo < p00);
    (
        lo,
        p11.wrapping_add(middle >> 16)
            .wrapping_add(middle_carry)
            .wrapping_add(lo_carry),
    )
}

/// The low 64 bits of `a * b`.
fn mul64(a: Pair, b: Pair) -> Pair {
    let low = mul_wide(a.0, b.0);
    (
        low.0,
        low.1
            .wrapping_add(a.0.wrapping_mul(b.1))
            .wrapping_add(a.1.wrapping_mul(b.0)),
    )
}

fn add64(a: Pair, b: Pair) -> Pair {
    let lo = a.0.wrapping_add(b.0);
    (lo, a.1.wrapping_add(b.1).wrapping_add(u32::from(lo < a.0)))
}

/// `a >> s` for `0 < s < 32`.
fn shr64(a: Pair, s: u32) -> Pair {
    ((a.0 >> s) | (a.1 << (32 - s)), a.1 >> s)
}

fn xor64(a: Pair, b: Pair) -> Pair {
    (a.0 ^ b.0, a.1 ^ b.1)
}

const GAMMA: Pair = (0x7f4a_7c15, 0x9e37_79b9);
const MIX1: Pair = (0x1ce4_e5b9, 0xbf58_476d);
const MIX2: Pair = (0x1331_11eb, 0x94d0_49bb);

/// Draw `n` (counting from 0) of the stream a generator seeded `seed` gives: what the shader's
/// `draw` returns, and what the `n + 1`-th `Rng::next_f32` returns on the CPU.
pub(crate) fn draw(seed: Pair, n: u32) -> f32 {
    let mut z = add64(seed, mul64((n.wrapping_add(1), 0), GAMMA));
    z = mul64(xor64(z, shr64(z, 30)), MIX1);
    z = mul64(xor64(z, shr64(z, 27)), MIX2);
    z = xor64(z, shr64(z, 31));
    (z.1 >> 8) as f32 / 16_777_216.0
}

/// The seed `tracer::bake_probe` gives probe `index`.
pub(crate) fn probe_seed(seed: u64, index: usize) -> u64 {
    seed ^ (index as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracer::Rng;

    #[test]
    fn the_pair_arithmetic_is_splitmix64() {
        for (seed, index) in [
            (0x00ac_ee00u64, 0usize),
            (0x00ac_ee00, 1),
            (0x00ac_ee00, 4095),
            (7, 12),
            (u64::MAX, 3),
            (0, 0),
        ] {
            let seed = probe_seed(seed, index);
            let mut rng = Rng::new(seed);
            for n in 0..20_000 {
                assert_eq!(
                    draw(split(seed), n).to_bits(),
                    rng.next_f32().to_bits(),
                    "seed {seed:#x}, draw {n}"
                );
            }
        }
    }

    #[test]
    fn wide_products_carry_correctly() {
        for (a, b) in [
            (u32::MAX, u32::MAX),
            (0xffff_0000, 0x0000_ffff),
            (0x8000_0001, 0xffff_fffe),
            (12345, 67890),
            (0, u32::MAX),
        ] {
            let wide = u64::from(a) * u64::from(b);
            assert_eq!(mul_wide(a, b), split(wide), "{a:#x} * {b:#x}");
        }
        let (a, b) = (0xdead_beef_0123_4567u64, 0xbf58_476d_1ce4_e5b9u64);
        assert_eq!(mul64(split(a), split(b)), split(a.wrapping_mul(b)));
        assert_eq!(add64(split(u64::MAX), split(1)), (0, 0));
    }
}
