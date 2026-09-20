//! The vault animation, in f32.
//!
//! Both functions take and return `f64` because that is the only float OrchestrateLang has,
//! but every value came from an f32 and the arithmetic happens in f32, so the heights match
//! what an equivalent Rust or C++ component would produce bit for bit.

/// How far a vault has risen `seconds` into an opening that lasts `span`, easing out so it
/// slows as it arrives. Before the opening starts and after it ends the answer is flat, so
/// a caller does not have to clamp the clock.
pub fn lift(seconds: f64, span: f64, height: f64) -> f64 {
    let (seconds, span, height) = (seconds as f32, span as f32, height as f32);
    if span <= 0.0 {
        return f64::from(height);
    }
    let t = (seconds / span).clamp(0.0, 1.0);
    // Ease out cubic: 1 - (1 - t)^3.
    let inverted = 1.0 - t;
    let eased = 1.0 - inverted * inverted * inverted;
    f64::from(eased * height)
}

/// `current` moved towards `target` at `rate` units a second, without overshooting.
pub fn settle(current: f64, target: f64, dt: f64, rate: f64) -> f64 {
    let (current, target, dt, rate) = (current as f32, target as f32, dt as f32, rate as f32);
    let step = rate * dt;
    let delta = target - current;
    let moved = if delta.abs() <= step {
        target
    } else {
        current + step * delta.signum()
    };
    f64::from(moved)
}
