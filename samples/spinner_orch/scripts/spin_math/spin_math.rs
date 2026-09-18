//! The Spinner's per-frame arithmetic, in f32.
//!
//! These two functions exist so the OrchestrateLang Spinner computes the same bits as
//! `samples/spinner_rust/src/lib.rs`. The values arrive as f64 (OrchestrateLang's only float
//! type) but every one of them came from an f32, so narrowing back is exact; the arithmetic
//! then happens in f32, in the same order as the Rust and C++ Spinners, and the f32 result
//! widens to f64 without loss.

/// The angle to turn this frame: `degrees_per_second.to_radians() * dt`, exactly as
/// `Spinner::on_tick` writes it.
pub fn spin(degrees_per_second: f64, dt: f64) -> f64 {
    let turn = (degrees_per_second as f32).to_radians() * (dt as f32);
    f64::from(turn)
}

/// The height this frame: `bob_height * (elapsed * bob_speed).sin()`, in f32. `sin` must be
/// f32's, not f64's: they differ in the last bit, and the screenshots would differ with them.
pub fn bob(bob_height: f64, elapsed: f64, bob_speed: f64) -> f64 {
    let height = (bob_height as f32) * ((elapsed as f32) * (bob_speed as f32)).sin();
    f64::from(height)
}
