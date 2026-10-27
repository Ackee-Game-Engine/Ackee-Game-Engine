//! The dissolve sample (Phase 74) in Rust. `samples/dissolve_cpp` implements the same components
//! in C++20; both run the shared scene in `samples/dissolve_assets` and render identically.
//!
//! The shapes are drawn by a material graph (`materials/dissolve.matgraph.ron`): noise over the
//! world position against the global material parameter `dissolve`, cut out where it is below
//! and glowing just above. The gameplay here only sets that one value and slides the shapes.

use ackee::prelude::*;

/// Burns everything with the dissolve graph away and back: the global material parameter
/// `dissolve`, from a little below 0 (whole) to a little above 1 (gone) and back, as a triangle
/// wave of the elapsed time -- plain arithmetic, so every language computes the same value.
#[derive(Component, Debug)]
pub struct Dissolver {
    /// Seconds for a full cycle: whole, gone, whole again.
    #[property]
    seconds: f32,
}

impl Default for Dissolver {
    fn default() -> Self {
        Self { seconds: 6.0 }
    }
}

impl Dissolver {
    /// The parameter at `elapsed` seconds.
    fn amount(&self, elapsed: f32) -> f32 {
        let t = elapsed / self.seconds.max(0.1);
        let wave = (2.0 * (t - t.floor()) - 1.0).abs();
        1.1 - 1.2 * wave
    }
}

impl Behaviour for Dissolver {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let amount = self.amount(ctx.elapsed() as f32);
        ctx.set_material_parameter("dissolve", [amount; 4]);
    }
}

/// Slides its entity back and forth along X about where it started, on an eased triangle wave
/// of the elapsed time, so the world-space noise moves across its surface: plain arithmetic, so
/// every language puts it in the same place.
#[derive(Component, Debug)]
pub struct Drift {
    /// How far either side of its rest it goes, in metres.
    #[property]
    distance: f32,
    /// Seconds for one swing there and back.
    #[property]
    seconds: f32,
    rest: f32,
}

impl Default for Drift {
    fn default() -> Self {
        Self {
            distance: 0.3,
            seconds: 4.0,
            rest: 0.0,
        }
    }
}

impl Drift {
    /// Where it is at `elapsed`, from -1 to 1 of its distance.
    fn offset(&self, elapsed: f32) -> f32 {
        let t = elapsed / self.seconds.max(0.1);
        let wave = (2.0 * (t - t.floor()) - 1.0).abs();
        let eased = wave * wave * (3.0 - 2.0 * wave);
        2.0 * eased - 1.0
    }
}

impl Behaviour for Drift {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        self.rest = ctx.transform().translation.x;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let x = self.rest + self.distance * self.offset(ctx.elapsed() as f32);
        let mut transform = ctx.transform_mut();
        transform.translation.x = x;
    }
}

ackee::module!("dissolve_rust", [Dissolver, Drift]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dissolve_runs_from_whole_to_gone_and_back() {
        let d = Dissolver::default();
        assert!(d.amount(0.0) < 0.0);
        assert!(d.amount(3.0) > 1.0);
        assert!((d.amount(1.5) - 0.5).abs() < 1e-6);
        assert_eq!(d.amount(6.0), d.amount(0.0));
    }
}
