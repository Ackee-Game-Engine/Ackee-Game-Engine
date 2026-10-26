//! Phase 87a state-graph sample in Rust: the sentry's machine written by hand.
//!
//! `samples/sentry_graph` runs the same sentry as a state graph
//! (`sentry_assets/ai/sentry.states.ron`) on the engine's state-graph runner;
//! `samples/sentry_cpp` is this module in C++20. The three must report the same numbers, so
//! this follows the runner's step exactly (`ackee_graph::state_graph`): enter the entry state on
//! the first step and do nothing else; then count the step, take an event's transition, else a
//! condition's or a timer's, else the utility's choice on its schedule, else the state's tick
//! on its schedule. Times are whole fixed steps, reached as the runner reaches them.

use ackee::prelude::*;

/// The states, as the `state` global numbers them.
const IDLE: i32 = 0;
const PATROL: i32 = 1;
const ALERT: i32 = 2;
const REST: i32 = 3;

/// How far floating-point steps may fall short of an `after` and still reach it (the runner's).
const CLOCK_SLACK: f64 = 1e-6;
/// How much better another state must score to be moved to.
const MARGIN: f32 = 0.25;

/// Whole steps in `seconds`, at least one: a schedule as the runner counts it.
fn steps(seconds: f64, step: f32) -> i32 {
    ((seconds / f64::from(step)).round() as i32).max(1)
}

/// Whether `steps` in a state have reached `seconds`.
fn reached(steps: i32, step: f32, seconds: f64) -> bool {
    f64::from(steps) * f64::from(step) + CLOCK_SLACK >= seconds
}

/// The sentry: idles, patrols, rests and is alerted, keeping its numbers in globals.
#[derive(Component, Debug, Default)]
pub struct Sentry {
    /// Whether it has entered its first state.
    #[property]
    started: bool,
    #[property]
    state: i32,
    /// Steps in the current state.
    #[property]
    in_state: i32,
}

impl Sentry {
    fn add(ctx: &mut Context<'_>, name: &str, amount: f64) {
        let value = ctx.global(name) + amount;
        ctx.set_global(name, value);
    }

    /// Enters a state: what the graph's enter functions do.
    fn enter(&mut self, ctx: &mut Context<'_>, state: i32) {
        self.state = state;
        self.in_state = 0;
        ctx.set_global("state", f64::from(state));
        Self::add(ctx, "changes", 1.0);
        match state {
            ALERT => Self::add(ctx, "alerts", 1.0),
            REST => Self::add(ctx, "rests", 1.0),
            _ => {}
        }
    }

    /// The scores the graph's `PatrolScore` and `RestScore` give, as the runner reads them.
    fn scores(ctx: &Context<'_>) -> (f32, f32) {
        let stamina = ctx.global("stamina");
        ((stamina / 100.0) as f32, ((100.0 - stamina) / 100.0) as f32)
    }
}

impl Behaviour for Sentry {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        if !self.started {
            self.started = true;
            self.enter(ctx, IDLE);
            return;
        }
        self.in_state += 1;
        // The event: a ping alerts it from any other state.
        let mut changed = false;
        if ctx.action_pressed("Ping") && self.state != ALERT {
            self.enter(ctx, ALERT);
            changed = true;
        }
        // Conditions and timers, by falling priority.
        if !changed {
            let to = match self.state {
                ALERT if ctx.global("stamina") < 25.0 => Some(REST),
                IDLE if reached(self.in_state, step, 0.5) => Some(PATROL),
                ALERT if reached(self.in_state, step, 1.0) => Some(PATROL),
                _ => None,
            };
            if let Some(to) = to {
                self.enter(ctx, to);
                changed = true;
            }
        }
        // Utility between the scored states, every half second.
        if !changed
            && (self.state == PATROL || self.state == REST)
            && self.in_state % steps(0.5, step) == 0
        {
            let (patrol, rest) = Self::scores(ctx);
            let (best, best_score) = if rest > patrol {
                (REST, rest)
            } else {
                (PATROL, patrol)
            };
            let mine = if self.state == PATROL { patrol } else { rest };
            if best != self.state && best_score > mine + MARGIN {
                self.enter(ctx, best);
                changed = true;
            }
        }
        // The state's own tick.
        if !changed {
            if self.state == PATROL && self.in_state % steps(0.25, step) == 0 {
                Self::add(ctx, "stamina", -10.0);
                Self::add(ctx, "x", 0.5);
                Self::add(ctx, "patrols", 1.0);
            } else if self.state == REST && self.in_state % steps(0.5, step) == 0 {
                Self::add(ctx, "stamina", 20.0);
            }
        }
    }
}

ackee::module!("sentry_rust", [Sentry]);
