//! The night market lights sample in Rust. `samples/lights_cpp` implements the same components
//! in C++20; both run the shared scene in `samples/lights_assets` and render identically.
//!
//! Hundreds of lanterns flicker like flames, stall lamps shine down on the counters, and the
//! camera circles the market. The lights are ordinary scene entities; the only gameplay code is
//! the flicker and the camera.

use ackee::OwnedValue;
use ackee::prelude::*;

/// Makes the entity's point or spot light flicker like a flame: its intensity wanders around
/// the value it started with, down by up to `amount` of it, changing course `speed` times a
/// second. `seed` gives each light its own pattern.
#[derive(Component, Debug)]
pub struct Flicker {
    #[property]
    amount: f32,
    #[property]
    speed: f32,
    #[property]
    seed: u32,
    /// The light's intensity when play began.
    #[property]
    base: f32,
    /// 1 for a point light, 2 for a spot light, 0 before play begins or without a light.
    #[property]
    light: u32,
}

impl Default for Flicker {
    fn default() -> Self {
        Self {
            amount: 0.35,
            speed: 7.0,
            seed: 1,
            base: 0.0,
            light: 0,
        }
    }
}

const LIGHT_COMPONENTS: [&str; 2] = ["PointLight", "SpotLight"];

/// A deterministic hash of `x` to [0, 1] (the same integer steps as the C++ sample).
fn hash(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0xffff) as f32 / 65535.0
}

/// Smooth value noise over time: random values at whole steps, eased in between.
fn noise(t: f32, seed: u32) -> f32 {
    let step = t.floor();
    let fraction = t - step;
    let index = step as u32;
    let salt = seed.wrapping_mul(0x9e37_79b9);
    let a = hash(index ^ salt);
    let b = hash(index.wrapping_add(1) ^ salt);
    let eased = fraction * fraction * (3.0 - 2.0 * fraction);
    a + (b - a) * eased
}

impl Behaviour for Flicker {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        let entity = ctx.entity();
        for (index, component) in LIGHT_COMPONENTS.iter().enumerate() {
            if let Some(OwnedValue::Value(Value::F32(intensity))) =
                ctx.field(entity, component, "intensity")
            {
                self.base = intensity;
                self.light = index as u32 + 1;
                return;
            }
        }
        ctx.warn("Flicker needs a point or spot light on its entity");
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if self.light == 0 {
            return;
        }
        let t = ctx.elapsed() as f32 * self.speed;
        let intensity = self.base * (1.0 - self.amount * noise(t, self.seed));
        let entity = ctx.entity();
        let component = LIGHT_COMPONENTS[(self.light - 1) as usize];
        ctx.set_field(entity, component, "intensity", Value::F32(intensity));
    }
}

/// Circles the camera around `center` at `radius` and `height`, looking at the center.
#[derive(Component, Debug)]
pub struct CameraOrbit {
    #[property]
    center: Vec3,
    #[property]
    radius: f32,
    #[property]
    height: f32,
    #[property]
    degrees_per_second: f32,
    #[property]
    start_degrees: f32,
}

impl Default for CameraOrbit {
    fn default() -> Self {
        Self {
            center: Vec3::new(0.0, 1.5, 0.0),
            radius: 14.0,
            height: 6.0,
            degrees_per_second: 6.0,
            start_degrees: 30.0,
        }
    }
}

impl Behaviour for CameraOrbit {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let degrees = self.start_degrees + ctx.elapsed() as f32 * self.degrees_per_second;
        let angle = degrees.to_radians();
        let position = self.center
            + Vec3::new(
                angle.sin() * self.radius,
                self.height,
                angle.cos() * self.radius,
            );
        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(self.center, Vec3::Y);
        ctx.set_transform(&camera);
    }
}

ackee::module!("lights_rust", [Flicker, CameraOrbit]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_stays_in_range_and_is_continuous() {
        let mut previous = noise(0.0, 7);
        for i in 1..2000 {
            let value = noise(i as f32 * 0.01, 7);
            assert!((0.0..=1.0).contains(&value));
            assert!((value - previous).abs() < 0.05, "smooth at {i}");
            previous = value;
        }
        assert_ne!(noise(3.5, 1), noise(3.5, 2), "seeds differ");
        assert_eq!(hash(0), 0.0);
    }
}
