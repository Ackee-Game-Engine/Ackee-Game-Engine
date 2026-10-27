//! Arithmetic that comes out the same on every machine, for the level-design meshes
//! (Phase 78): a blockout or a spline built on Windows and on Linux must give the same bytes,
//! which a test pins by hash.
//!
//! Addition, multiplication, division and the square root are correctly rounded by IEEE 754,
//! so they agree everywhere. `sin` and `cos` are not: each platform's maths library rounds
//! them its own way, and a last-bit difference in one corner of an arch changes the mesh's
//! hash. [`sin_cos_degrees`] is built from the four exact operations alone.

/// The sine and cosine of `degrees`, from `+ - * /` alone, so the same on every platform.
///
/// Multiples of 90° are exact (`cos 90° == 0.0`, not `6e-17`), which keeps a doorway turned a
/// quarter of the way round square to the wall it is cut in.
pub fn sin_cos_degrees(degrees: f64) -> (f64, f64) {
    if !degrees.is_finite() {
        return (0.0, 1.0);
    }
    // `%` is exact (its result is always representable), and so is `floor`.
    let mut turn = degrees % 360.0;
    if turn < 0.0 {
        turn += 360.0;
    }
    let quadrant = (turn / 90.0).floor();
    let rest = turn - quadrant * 90.0;
    let (s, c) = if rest <= 45.0 {
        series(rest * (std::f64::consts::PI / 180.0))
    } else {
        let (s, c) = series((90.0 - rest) * (std::f64::consts::PI / 180.0));
        (c, s)
    };
    match quadrant as i64 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// Taylor series of sine and cosine for `|x| <= π/4`, to well under an ulp.
fn series(x: f64) -> (f64, f64) {
    let x2 = x * x;
    let mut sin = 0.0;
    let mut cos = 0.0;
    // Summed smallest term first, so the result is as accurate as the terms are.
    let mut sin_terms = [0.0f64; 10];
    let mut cos_terms = [0.0f64; 10];
    let mut s = x;
    let mut c = 1.0;
    for n in 0..10 {
        sin_terms[n] = s;
        cos_terms[n] = c;
        let k = (2 * n + 2) as f64;
        s = -s * x2 / (k * (k + 1.0));
        c = -c * x2 / ((k - 1.0) * k);
    }
    for n in (0..10).rev() {
        sin += sin_terms[n];
        cos += cos_terms[n];
    }
    (sin, cos)
}

/// FNV-1a over bytes: the hash the level-design tests pin, and the name a generated mesh's
/// file is given. Not for anything that needs to resist an adversary.
#[derive(Debug, Clone, Copy)]
pub struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn write_f32s(&mut self, values: &[f32]) {
        for v in values {
            self.write(&v.to_le_bytes());
        }
    }

    pub fn write_u32s(&mut self, values: &[u32]) {
        for v in values {
            self.write(&v.to_le_bytes());
        }
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

/// A small, seeded random sequence (SplitMix64) for placement: the same seed gives the same
/// numbers everywhere, which is what lets a scatter or a spline's instances be replayed.
#[derive(Debug, Clone)]
pub struct Sequence(u64);

impl Sequence {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// A number in `[low, high)` (or `low` when the range is empty).
    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        if high <= low {
            return low;
        }
        low + (high - low) * self.unit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_and_cosine_match_the_library() {
        let mut d = -720.0;
        while d <= 720.0 {
            let (s, c) = sin_cos_degrees(d);
            let r = d.to_radians();
            assert!((s - r.sin()).abs() < 2e-15, "sin {d}: {s} vs {}", r.sin());
            assert!((c - r.cos()).abs() < 2e-15, "cos {d}: {c} vs {}", r.cos());
            d += 0.37;
        }
    }

    #[test]
    fn quarter_turns_are_exact() {
        assert_eq!(sin_cos_degrees(0.0), (0.0, 1.0));
        assert_eq!(sin_cos_degrees(90.0), (1.0, 0.0));
        assert_eq!(sin_cos_degrees(180.0), (0.0, -1.0));
        assert_eq!(sin_cos_degrees(270.0), (-1.0, 0.0));
        assert_eq!(sin_cos_degrees(-90.0), (-1.0, 0.0));
    }

    #[test]
    fn sequences_repeat() {
        let a: Vec<u64> = {
            let mut s = Sequence::new(7);
            (0..4).map(|_| s.next_u64()).collect()
        };
        let mut s = Sequence::new(7);
        let b: Vec<u64> = (0..4).map(|_| s.next_u64()).collect();
        assert_eq!(a, b);
        let mut s = Sequence::new(7);
        for _ in 0..1000 {
            let u = s.unit();
            assert!((0.0..1.0).contains(&u));
        }
    }
}
