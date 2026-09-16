//! The OrchestrateLang showcase's native half: a `Beacon` written in Rust.
//!
//! `scripts/main.orch` (OrchestrateLang) calls the beacon's `pulse` function every second and
//! when Space is pressed. Each pulse tells the program through the Orchestrator component's
//! `send` function, and the program hands the count to a Python landline (`scripts/quests.py`)
//! that completes a quest every third pulse and updates the status line through the engine.

use ackee::prelude::*;

/// Glows and hops when pulsed.
#[derive(Component, Debug)]
#[event(pulsed(count: i32))]
pub struct Beacon {
    /// Pulses so far.
    #[property(read_only)]
    pulses: i32,
    /// How high a pulse lifts the beacon.
    #[property]
    hop_height: f32,
    #[property(read_only)]
    glow: f32,
    rest_height: f32,
    /// A pulse still to report to the OrchestrateLang program.
    pending_report: bool,
}

impl Default for Beacon {
    fn default() -> Self {
        Self {
            pulses: 0,
            hop_height: 0.6,
            glow: 0.0,
            rest_height: 0.5,
            pending_report: false,
        }
    }
}

#[ackee::functions]
impl Beacon {
    /// Pulses once: emits `pulsed` and reports to the OrchestrateLang program on the next tick.
    /// Returns the count.
    #[function(graph)]
    fn pulse(&mut self, ctx: &mut Context<'_>) -> i32 {
        self.pulses += 1;
        self.glow = 1.0;
        self.pending_report = true;
        ctx.emit_event("pulsed", &[Value::I32(self.pulses)]);
        self.pulses
    }
}

impl Behaviour for Beacon {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        self.rest_height = ctx.transform().translation.y;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        // Reporting happens here, not in `pulse`: the program calls `pulse` from its own
        // callback, and a component can't be called through the engine while it is running one.
        if self.pending_report {
            self.pending_report = false;
            if let Some(director) = ctx.find_entity("Director") {
                let count = self.pulses.to_string();
                ctx.call_function(
                    director,
                    "Orchestrator",
                    "send",
                    &[Value::String("pulsed"), Value::String(&count)],
                );
            }
        }
        self.glow = (self.glow - dt * 2.0).max(0.0);
        let height = self.rest_height + self.hop_height * self.glow;
        let mut transform = ctx.transform_mut();
        transform.translation.y = height;
        transform.rotate_y(dt * (0.5 + 4.0 * self.glow));
    }
}

ackee::module!("orchestrate_showcase_rust", [Beacon]);
