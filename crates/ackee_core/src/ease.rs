//! Easing curves (Phase 31f): the engine's copy of the set both SDKs carry.
//!
//! Only polynomial and piecewise curves are here — quadratic to quintic, smoothstep and
//! smootherstep, back and bounce — because they are made of additions and multiplications,
//! which IEEE 754 rounds the same way in every language: the Rust SDK (`ackee::ease`), the C++
//! SDK (`ackee::ease`), the graph VM's `Tween` node and this module give byte-identical results
//! for the same input. Sine, exponential and elastic curves would depend on each language's
//! maths library, so they are left out.
//!
//! Each function takes the progress `t`, clamped to `[0, 1]` (a NaN is 0), and returns the eased
//! progress: 0 at 0 and 1 at 1. Back curves overshoot in between; nothing else leaves `[0, 1]`.
//! The operations are written one at a time, in the order the SDKs write them, so that no
//! compiler is tempted to fuse a multiply and an add.

/// An easing curve, numbered as the SDKs and the graph's `Tween` node number them.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Ease {
    #[default]
    Linear = 0,
    QuadIn = 1,
    QuadOut = 2,
    QuadInOut = 3,
    CubicIn = 4,
    CubicOut = 5,
    CubicInOut = 6,
    QuartIn = 7,
    QuartOut = 8,
    QuartInOut = 9,
    QuintIn = 10,
    QuintOut = 11,
    QuintInOut = 12,
    Smoothstep = 13,
    Smootherstep = 14,
    BackIn = 15,
    BackOut = 16,
    BackInOut = 17,
    BounceIn = 18,
    BounceOut = 19,
    BounceInOut = 20,
}

impl Ease {
    /// Every curve, in number order.
    pub const ALL: [Ease; 21] = [
        Ease::Linear,
        Ease::QuadIn,
        Ease::QuadOut,
        Ease::QuadInOut,
        Ease::CubicIn,
        Ease::CubicOut,
        Ease::CubicInOut,
        Ease::QuartIn,
        Ease::QuartOut,
        Ease::QuartInOut,
        Ease::QuintIn,
        Ease::QuintOut,
        Ease::QuintInOut,
        Ease::Smoothstep,
        Ease::Smootherstep,
        Ease::BackIn,
        Ease::BackOut,
        Ease::BackInOut,
        Ease::BounceIn,
        Ease::BounceOut,
        Ease::BounceInOut,
    ];

    /// The curve a number names, or `None`.
    pub fn from_index(index: i64) -> Option<Ease> {
        usize::try_from(index)
            .ok()
            .and_then(|i| Ease::ALL.get(i).copied())
    }

    /// Its name, as the graph editor shows it.
    pub fn name(self) -> &'static str {
        match self {
            Ease::Linear => "Linear",
            Ease::QuadIn => "QuadIn",
            Ease::QuadOut => "QuadOut",
            Ease::QuadInOut => "QuadInOut",
            Ease::CubicIn => "CubicIn",
            Ease::CubicOut => "CubicOut",
            Ease::CubicInOut => "CubicInOut",
            Ease::QuartIn => "QuartIn",
            Ease::QuartOut => "QuartOut",
            Ease::QuartInOut => "QuartInOut",
            Ease::QuintIn => "QuintIn",
            Ease::QuintOut => "QuintOut",
            Ease::QuintInOut => "QuintInOut",
            Ease::Smoothstep => "Smoothstep",
            Ease::Smootherstep => "Smootherstep",
            Ease::BackIn => "BackIn",
            Ease::BackOut => "BackOut",
            Ease::BackInOut => "BackInOut",
            Ease::BounceIn => "BounceIn",
            Ease::BounceOut => "BounceOut",
            Ease::BounceInOut => "BounceInOut",
        }
    }

    /// The curve at `t`.
    pub fn apply(self, t: f32) -> f32 {
        let t = clamp01(t);
        match self {
            Ease::Linear => t,
            Ease::QuadIn => power_in(t, 2),
            Ease::QuadOut => power_out(t, 2),
            Ease::QuadInOut => power_in_out(t, 2),
            Ease::CubicIn => power_in(t, 3),
            Ease::CubicOut => power_out(t, 3),
            Ease::CubicInOut => power_in_out(t, 3),
            Ease::QuartIn => power_in(t, 4),
            Ease::QuartOut => power_out(t, 4),
            Ease::QuartInOut => power_in_out(t, 4),
            Ease::QuintIn => power_in(t, 5),
            Ease::QuintOut => power_out(t, 5),
            Ease::QuintInOut => power_in_out(t, 5),
            Ease::Smoothstep => smoothstep(t),
            Ease::Smootherstep => smootherstep(t),
            Ease::BackIn => back_in(t),
            Ease::BackOut => back_out(t),
            Ease::BackInOut => back_in_out(t),
            Ease::BounceIn => bounce_in(t),
            Ease::BounceOut => bounce_out(t),
            Ease::BounceInOut => bounce_in_out(t),
        }
    }
}

/// The curve numbered `index` at `t`; linear for a number that names none.
pub fn ease(index: i64, t: f32) -> f32 {
    Ease::from_index(index).unwrap_or_default().apply(t)
}

/// `t` in `[0, 1]`, with a NaN as 0.
pub fn clamp01(t: f32) -> f32 {
    if t > 0.0 {
        if t < 1.0 { t } else { 1.0 }
    } else {
        0.0
    }
}

/// `t` to the `n`th power, multiplied out left to right.
fn power(t: f32, n: u32) -> f32 {
    let mut result = t;
    for _ in 1..n {
        result *= t;
    }
    result
}

fn power_in(t: f32, n: u32) -> f32 {
    power(t, n)
}

fn power_out(t: f32, n: u32) -> f32 {
    let u = 1.0 - t;
    1.0 - power(u, n)
}

fn power_in_out(t: f32, n: u32) -> f32 {
    if t < 0.5 {
        // 2^(n-1) t^n
        let scale = power(2.0, n - 1);
        scale * power(t, n)
    } else {
        let two_t = 2.0 * t;
        let u = 2.0 - two_t;
        let half = power(u, n) * 0.5;
        1.0 - half
    }
}

/// `3t² - 2t³`, as `t·t·(3 - 2t)`.
pub fn smoothstep(t: f32) -> f32 {
    let t = clamp01(t);
    let two_t = 2.0 * t;
    let tail = 3.0 - two_t;
    t * t * tail
}

/// `6t⁵ - 15t⁴ + 10t³`, as `t·t·t·(t·(6t - 15) + 10)`.
pub fn smootherstep(t: f32) -> f32 {
    let t = clamp01(t);
    let six_t = t * 6.0;
    let inner = six_t - 15.0;
    let scaled = t * inner;
    let tail = scaled + 10.0;
    t * t * t * tail
}

const BACK_C1: f32 = 1.70158;
const BACK_C2: f32 = 2.5949095;
const BACK_C3: f32 = 2.70158;

fn back_in(t: f32) -> f32 {
    let cubic = BACK_C3 * t * t * t;
    let square = BACK_C1 * t * t;
    cubic - square
}

fn back_out(t: f32) -> f32 {
    let u = t - 1.0;
    let cubic = BACK_C3 * u * u * u;
    let square = BACK_C1 * u * u;
    let sum = 1.0 + cubic;
    sum + square
}

fn back_in_out(t: f32) -> f32 {
    if t < 0.5 {
        let two_t = 2.0 * t;
        let slope = (BACK_C2 + 1.0) * two_t;
        let inner = slope - BACK_C2;
        let value = two_t * two_t * inner;
        value * 0.5
    } else {
        let two_t = 2.0 * t;
        let u = two_t - 2.0;
        let slope = (BACK_C2 + 1.0) * u;
        let inner = slope + BACK_C2;
        let value = u * u * inner;
        let lifted = value + 2.0;
        lifted * 0.5
    }
}

const BOUNCE_N1: f32 = 7.5625;
const BOUNCE_D1: f32 = 2.75;

fn bounce_out(t: f32) -> f32 {
    if t < 1.0 / BOUNCE_D1 {
        BOUNCE_N1 * t * t
    } else if t < 2.0 / BOUNCE_D1 {
        let u = t - 1.5 / BOUNCE_D1;
        let value = BOUNCE_N1 * u * u;
        value + 0.75
    } else if t < 2.5 / BOUNCE_D1 {
        let u = t - 2.25 / BOUNCE_D1;
        let value = BOUNCE_N1 * u * u;
        value + 0.9375
    } else {
        let u = t - 2.625 / BOUNCE_D1;
        let value = BOUNCE_N1 * u * u;
        value + 0.984375
    }
}

fn bounce_in(t: f32) -> f32 {
    1.0 - bounce_out(1.0 - t)
}

fn bounce_in_out(t: f32) -> f32 {
    if t < 0.5 {
        let two_t = 2.0 * t;
        let value = 1.0 - bounce_out(1.0 - two_t);
        value * 0.5
    } else {
        let two_t = 2.0 * t;
        let value = 1.0 + bounce_out(two_t - 1.0);
        value * 0.5
    }
}

/// FNV-1a over the bits of every curve at 0, 1/256, ... 1 and a few points outside: what the
/// SDKs' tests and the probe modules compare across languages.
pub fn fingerprint() -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    let mut feed = |value: f32| {
        for byte in value.to_bits().to_le_bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
    };
    for curve in Ease::ALL {
        for step in 0..=256u32 {
            feed(curve.apply(step as f32 / 256.0));
        }
        for t in [-1.0, 1.5, 0.333_333_34, 0.999_999_94] {
            feed(curve.apply(t));
        }
    }
    hash
}

/// [`fingerprint`]'s value, pinned: the SDKs check theirs against it.
pub const EASE_FINGERPRINT: u32 = 0xaace_a850;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curve_starts_at_0_and_ends_at_1() {
        for curve in Ease::ALL {
            assert_eq!(curve.apply(0.0), 0.0, "{curve:?}");
            assert_eq!(curve.apply(1.0), 1.0, "{curve:?}");
            assert_eq!(curve.apply(-3.0), 0.0, "{curve:?} clamps");
            assert_eq!(curve.apply(f32::NAN), 0.0, "{curve:?} takes a NaN as 0");
        }
    }

    #[test]
    fn the_curves_are_the_textbook_ones() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-6;
        assert!(close(Ease::QuadIn.apply(0.5), 0.25));
        assert!(close(Ease::CubicOut.apply(0.5), 0.875));
        assert!(close(Ease::QuintInOut.apply(0.25), 16.0 * 0.25f32.powi(5)));
        assert!(close(Ease::Smoothstep.apply(0.25), 0.15625));
        assert!(close(Ease::Smootherstep.apply(0.5), 0.5));
        assert!(Ease::BackIn.apply(0.2) < 0.0, "back overshoots");
        assert!(Ease::BackOut.apply(0.8) > 1.0);
        assert!(close(Ease::BounceOut.apply(0.5), 0.765625));
        for curve in Ease::ALL {
            let mid = curve.apply(0.5);
            assert!(mid.is_finite(), "{curve:?}");
        }
    }

    #[test]
    fn numbers_name_curves_and_strangers_are_linear() {
        assert_eq!(Ease::from_index(13), Some(Ease::Smoothstep));
        assert_eq!(Ease::from_index(21), None);
        assert_eq!(Ease::from_index(-1), None);
        assert_eq!(ease(99, 0.3), 0.3);
        for (i, curve) in Ease::ALL.iter().enumerate() {
            assert_eq!(*curve as usize, i);
        }
    }

    /// The fingerprint the SDKs' own tests check against: if this changes, a curve changed,
    /// and the Rust SDK, the C++ SDK and the graph's `Tween` node must change with it.
    #[test]
    fn the_fingerprint_is_pinned() {
        assert_eq!(fingerprint(), EASE_FINGERPRINT, "{:#010x}", fingerprint());
    }
}
