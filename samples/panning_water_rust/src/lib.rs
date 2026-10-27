//! The panning water sample (Phase 74) in Rust. `samples/panning_water_cpp` implements the same
//! component in C++20; both run the shared scene in `samples/panning_water_assets` and render
//! identically.
//!
//! The water is a material graph (`materials/water.matgraph.ron`) whose normals pan with the
//! game's time, which the engine hands every graph: the gameplay here only bobs the buoys.

use ackee::prelude::*;

/// Bobs its entity up and down about where it started, on an eased triangle wave of the elapsed
/// time: plain arithmetic, so every language moves it to the same place.
#[derive(Component, Debug)]
pub struct Buoy {
    /// How far above and below its rest it goes, in metres.
    #[property]
    height: f32,
    /// Seconds for one bob: up, down and up again.
    #[property]
    seconds: f32,
    rest: f32,
}

impl Default for Buoy {
    fn default() -> Self {
        Self {
            height: 0.1,
            seconds: 2.5,
            rest: 0.0,
        }
    }
}

impl Buoy {
    /// Where it is at `elapsed`, from -1 to 1 of its height.
    fn offset(&self, elapsed: f32) -> f32 {
        let t = elapsed / self.seconds.max(0.1);
        let wave = (2.0 * (t - t.floor()) - 1.0).abs();
        let eased = wave * wave * (3.0 - 2.0 * wave);
        2.0 * eased - 1.0
    }
}

impl Behaviour for Buoy {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        self.rest = ctx.transform().translation.y;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let y = self.rest + self.height * self.offset(ctx.elapsed() as f32);
        let mut transform = ctx.transform_mut();
        transform.translation.y = y;
    }
}

ackee::module!("panning_water_rust", [Buoy]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buoy_bobs_between_its_limits() {
        let b = Buoy::default();
        assert_eq!(b.offset(0.0), 1.0);
        assert_eq!(b.offset(1.25), -1.0);
        assert!(b.offset(0.6).abs() < 1.0);
    }
}
