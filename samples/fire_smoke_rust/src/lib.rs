//! The fire-and-smoke sample (Phase 76) in Rust. `samples/fire_smoke_cpp` implements the same
//! component in C++20; both run the shared scene in `samples/fire_smoke_assets` and render and
//! report identically.
//!
//! The fire is an effect (`effects/fire.fx.ron`): module stacks for its flames, smoke and
//! embers, a CPU module that swirls the smoke on the fixed step, a GPU module that colours the
//! embers, and particle lights. The gameplay here only stokes it: a shower of embers on every
//! beat.

use ackee::prelude::*;

/// Throws `count` embers from the fire's ember emitter (`<entity>/embers`) at the start of each
/// `interval` seconds of the elapsed time: plain arithmetic on the elapsed time, so every
/// language bursts on the same frames.
#[derive(Component, Debug)]
pub struct Stoker {
    /// Seconds between showers.
    #[property]
    interval: f32,
    /// Embers a shower.
    #[property]
    count: u32,
    last_beat: i64,
}

impl Default for Stoker {
    fn default() -> Self {
        Self {
            interval: 1.0,
            count: 24,
            last_beat: 0,
        }
    }
}

impl Stoker {
    /// Which beat `elapsed` seconds is in.
    fn beat(&self, elapsed: f64) -> i64 {
        (elapsed / f64::from(self.interval.max(0.1))).floor() as i64
    }
}

impl Behaviour for Stoker {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let beat = self.beat(ctx.elapsed());
        if beat <= self.last_beat {
            return;
        }
        self.last_beat = beat;
        if let Some(embers) = ctx.find_entity("Fire/embers") {
            ctx.burst_particles(embers, self.count);
        }
    }
}

ackee::module!("fire_smoke_rust", [Stoker]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stoker_beats_on_whole_intervals() {
        let s = Stoker::default();
        assert_eq!(s.beat(0.0), 0);
        assert_eq!(s.beat(0.99), 0);
        assert_eq!(s.beat(1.0), 1);
        assert_eq!(s.beat(2.5), 2);
    }
}
