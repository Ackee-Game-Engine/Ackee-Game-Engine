//! Easing curves (Phase 31f): the same set the C++ SDK has (`ackee::ease`), with the same
//! formulas, so gameplay in either language eases to the same bits.
//!
//! Only polynomial and piecewise curves are here — quadratic to quintic, smoothstep and
//! smootherstep, back and bounce — because they are made of additions and multiplications,
//! which IEEE 754 rounds the same way in every language. Sine, exponential and elastic curves
//! would depend on each language's maths library, so they are left out. The graph's `Tween`
//! node eases with the same curves (its `Ease` pin, linear by default), numbered as [`Ease`]
//! numbers them.
//!
//! Each function takes the progress `t`, clamped to `[0, 1]` (a NaN is 0), and returns the eased
//! progress: 0 at 0 and 1 at 1. Back curves overshoot in between; nothing else leaves `[0, 1]`.
//! The operations are written one at a time, in the order the C++ SDK writes them.
//!
//! ```
//! use ackee::ease::{self, Ease};
//!
//! assert_eq!(ease::quad_in(0.5), 0.25);
//! assert_eq!(Ease::CubicOut.apply(0.5), 0.875);
//! assert_eq!(ease::lerp(10.0, 20.0, ease::smoothstep(0.5)), 15.0);
//! ```

/// An easing curve, numbered as the C++ SDK and the graph's `Tween` node number them.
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

    /// The curve at `t`.
    pub fn apply(self, t: f32) -> f32 {
        let t = clamp01(t);
        match self {
            Ease::Linear => t,
            Ease::QuadIn => power(t, 2),
            Ease::QuadOut => power_out(t, 2),
            Ease::QuadInOut => power_in_out(t, 2),
            Ease::CubicIn => power(t, 3),
            Ease::CubicOut => power_out(t, 3),
            Ease::CubicInOut => power_in_out(t, 3),
            Ease::QuartIn => power(t, 4),
            Ease::QuartOut => power_out(t, 4),
            Ease::QuartInOut => power_in_out(t, 4),
            Ease::QuintIn => power(t, 5),
            Ease::QuintOut => power_out(t, 5),
            Ease::QuintInOut => power_in_out(t, 5),
            Ease::Smoothstep => smoothstep_unclamped(t),
            Ease::Smootherstep => smootherstep_unclamped(t),
            Ease::BackIn => back_in_unclamped(t),
            Ease::BackOut => back_out_unclamped(t),
            Ease::BackInOut => back_in_out_unclamped(t),
            Ease::BounceIn => bounce_in_unclamped(t),
            Ease::BounceOut => bounce_out_unclamped(t),
            Ease::BounceInOut => bounce_in_out_unclamped(t),
        }
    }
}

/// `t` in `[0, 1]`, with a NaN as 0.
pub fn clamp01(t: f32) -> f32 {
    if t > 0.0 {
        if t < 1.0 { t } else { 1.0 }
    } else {
        0.0
    }
}

/// `a` to `b` by `t`, unclamped: `a + (b - a)·t`.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    let span = b - a;
    let step = span * t;
    a + step
}

fn power(t: f32, n: u32) -> f32 {
    let mut result = t;
    for _ in 1..n {
        result *= t;
    }
    result
}

fn power_out(t: f32, n: u32) -> f32 {
    let u = 1.0 - t;
    1.0 - power(u, n)
}

fn power_in_out(t: f32, n: u32) -> f32 {
    if t < 0.5 {
        let scale = power(2.0, n - 1);
        scale * power(t, n)
    } else {
        let two_t = 2.0 * t;
        let u = 2.0 - two_t;
        let half = power(u, n) * 0.5;
        1.0 - half
    }
}

fn smoothstep_unclamped(t: f32) -> f32 {
    let two_t = 2.0 * t;
    let tail = 3.0 - two_t;
    t * t * tail
}

fn smootherstep_unclamped(t: f32) -> f32 {
    let six_t = t * 6.0;
    let inner = six_t - 15.0;
    let scaled = t * inner;
    let tail = scaled + 10.0;
    t * t * t * tail
}

const BACK_C1: f32 = 1.70158;
const BACK_C2: f32 = 2.5949095;
const BACK_C3: f32 = 2.70158;

fn back_in_unclamped(t: f32) -> f32 {
    let cubic = BACK_C3 * t * t * t;
    let square = BACK_C1 * t * t;
    cubic - square
}

fn back_out_unclamped(t: f32) -> f32 {
    let u = t - 1.0;
    let cubic = BACK_C3 * u * u * u;
    let square = BACK_C1 * u * u;
    let sum = 1.0 + cubic;
    sum + square
}

fn back_in_out_unclamped(t: f32) -> f32 {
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

fn bounce_out_unclamped(t: f32) -> f32 {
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

fn bounce_in_unclamped(t: f32) -> f32 {
    1.0 - bounce_out_unclamped(1.0 - t)
}

fn bounce_in_out_unclamped(t: f32) -> f32 {
    if t < 0.5 {
        let two_t = 2.0 * t;
        let value = 1.0 - bounce_out_unclamped(1.0 - two_t);
        value * 0.5
    } else {
        let two_t = 2.0 * t;
        let value = 1.0 + bounce_out_unclamped(two_t - 1.0);
        value * 0.5
    }
}

macro_rules! curves {
    ($($(#[$doc:meta])* $name:ident => $curve:ident,)*) => {
        $(
            $(#[$doc])*
            pub fn $name(t: f32) -> f32 {
                Ease::$curve.apply(t)
            }
        )*
    };
}

curves! {
    /// Quadratic, setting off from rest.
    quad_in => QuadIn,
    /// Quadratic, coming to rest.
    quad_out => QuadOut,
    /// Quadratic, setting off and coming to rest.
    quad_in_out => QuadInOut,
    /// Cubic, setting off from rest.
    cubic_in => CubicIn,
    /// Cubic, coming to rest.
    cubic_out => CubicOut,
    /// Cubic, setting off and coming to rest.
    cubic_in_out => CubicInOut,
    /// Quartic, setting off from rest.
    quart_in => QuartIn,
    /// Quartic, coming to rest.
    quart_out => QuartOut,
    /// Quartic, setting off and coming to rest.
    quart_in_out => QuartInOut,
    /// Quintic, setting off from rest.
    quint_in => QuintIn,
    /// Quintic, coming to rest.
    quint_out => QuintOut,
    /// Quintic, setting off and coming to rest.
    quint_in_out => QuintInOut,
    /// `3t² - 2t³`: level at both ends.
    smoothstep => Smoothstep,
    /// `6t⁵ - 15t⁴ + 10t³`: level, and with no change of acceleration, at both ends.
    smootherstep => Smootherstep,
    /// Backing up a little before setting off.
    back_in => BackIn,
    /// Overshooting a little before coming to rest.
    back_out => BackOut,
    /// Backing up, then overshooting.
    back_in_out => BackInOut,
    /// Bouncing up off the start.
    bounce_in => BounceIn,
    /// Bouncing to rest at the end, like a dropped ball.
    bounce_out => BounceOut,
    /// Bouncing off the start and to rest at the end.
    bounce_in_out => BounceInOut,
}

/// FNV-1a over the bits of every curve at 0, 1/256, ... 1 and a few points outside: the number
/// both SDKs' tests compare, so that a change to a curve in one language and not the other
/// fails.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curve_starts_at_0_and_ends_at_1() {
        for curve in Ease::ALL {
            assert_eq!(curve.apply(0.0), 0.0, "{curve:?}");
            assert_eq!(curve.apply(1.0), 1.0, "{curve:?}");
            assert_eq!(curve.apply(f32::NAN), 0.0, "{curve:?}");
        }
    }

    /// The engine's copy (`ackee_core::ease`) and the C++ SDK's (`sdk_behavior.cpp`) pin the
    /// same number.
    #[test]
    fn the_fingerprint_is_the_engine_s() {
        assert_eq!(fingerprint(), FINGERPRINT, "{:#010x}", fingerprint());
    }

    const FINGERPRINT: u32 = 0xaace_a850;
}
