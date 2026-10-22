//! The night market lights sample in Rust. `samples/lights_cpp` implements the same components
//! in C++20; both run the shared scene in `samples/lights_assets` and render identically.
//!
//! Hundreds of lanterns flicker like flames, stall lamps shine down on the counters, and the
//! camera circles the market. The lights are ordinary scene entities. Five thousand shoppers walk
//! the square (Phase 67): the crowd steers them, and `Shoppers` sends them to the stalls. The
//! only other gameplay code is the flicker and the camera.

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

/// No agent: what `Shoppers::own` holds until it has added its shopper.
const NO_AGENT: u32 = u32::MAX;

/// The two ends of the aisle, relative to the crowd.
const AISLE_ENDS: [Vec3; 2] = [Vec3::new(0.0, 0.0, -34.0), Vec3::new(0.0, 0.0, 34.0)];

/// Keeps the market's crowd busy (Phase 67). Every `interval` seconds it sends one of the
/// crowd's agents to the front of a stall, the agents and stalls taken in turn, and it walks a
/// shopper of its own up and down the aisle. It sits on the crowd's entity and keeps the
/// globals `shoppers_sent`, `shoppers_arrived` and `shopper_trips` up to date.
#[derive(Component, Debug)]
pub struct Shoppers {
    #[property]
    interval: f32,
    /// When the next agent is sent, in seconds since play began.
    #[property]
    next: f32,
    /// How many agents have been sent to stalls.
    #[property]
    sent: u32,
    /// The shopper this component added, or `NO_AGENT`.
    #[property]
    own: u32,
    /// Which end of the aisle its shopper is heading for.
    #[property]
    end: u32,
    /// How many times its shopper has walked the aisle.
    #[property]
    trips: u32,
}

impl Default for Shoppers {
    fn default() -> Self {
        Self {
            interval: 2.0,
            next: 0.0,
            sent: 0,
            own: NO_AGENT,
            end: 1,
            trips: 0,
        }
    }
}

impl Behaviour for Shoppers {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let crowd = ctx.entity();
        let count = ctx.crowd_agent_count(crowd);
        if count == 0 {
            // Not walking yet: the crowd makes its agents on its first fixed step.
            return;
        }
        if self.own == NO_AGENT {
            let start = Vec3::new(0.0, 0.0, -30.0);
            self.own = ctx
                .add_crowd_agent(crowd, start, AISLE_ENDS[self.end as usize])
                .unwrap_or(NO_AGENT);
        }
        let now = ctx.elapsed() as f32;
        if now < self.next {
            return;
        }
        self.next += self.interval.max(0.1);
        if let Some(own) = ctx.crowd_agent(crowd, self.own)
            && own.arrived
        {
            self.end ^= 1;
            self.trips += 1;
            ctx.set_crowd_agent_goal(crowd, self.own, AISLE_ENDS[self.end as usize]);
        }
        let agent = self.sent.wrapping_mul(37) % count;
        if agent != self.own {
            let stall = self.sent % 20;
            let side = if stall < 10 { -1.0 } else { 1.0 };
            let front = Vec3::new(side * 3.5, 0.0, -27.0 + 6.0 * (stall % 10) as f32);
            ctx.set_crowd_agent_goal(crowd, agent, front);
        }
        self.sent += 1;
        let arrived = ctx.crowd_arrived_count(crowd);
        ctx.set_global("shoppers_sent", f64::from(self.sent));
        ctx.set_global("shoppers_arrived", f64::from(arrived));
        ctx.set_global("shopper_trips", f64::from(self.trips));
    }
}

ackee::module!("lights_rust", [Flicker, CameraOrbit, Shoppers]);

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
