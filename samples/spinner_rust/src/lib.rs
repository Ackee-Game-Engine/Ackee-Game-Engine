//! The Spinner component in Rust. Compare with `samples/spinner_cpp/src/spinner.cpp`.
//!
//! Edit the values below, run `ackee build samples/spinner_rust`, and a running
//! `ackee run` session picks up the change without restarting.

use ackee::prelude::*;

/// Spins its entity around the Y axis and bobs it up and down.
#[derive(Component, Debug)]
pub struct Spinner {
    #[property]
    degrees_per_second: f32,
    #[property]
    bob_height: f32,
    #[property]
    bob_speed: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self {
            degrees_per_second: 90.0,
            bob_height: 0.25,
            bob_speed: 2.0,
        }
    }
}

impl Behaviour for Spinner {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.info(format_args!(
            "Rust Spinner started on entity {} ({} deg/s)",
            ctx.entity().index(),
            self.degrees_per_second
        ));
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let height = self.bob_height * (ctx.elapsed() as f32 * self.bob_speed).sin();
        let mut transform = ctx.transform_mut();
        transform.rotate_y(self.degrees_per_second.to_radians() * dt);
        transform.translation.y = height;
    }
}

ackee::module!("spinner_rust", [Spinner]);
