//! The rules sample (ABI 1.56) in Rust: a game that brings its own physics.
//!
//! Every named system of the engine's schedule is a rule that gameplay can switch off, switch
//! on again or replace (ADR 0156). This game is data and systems only, with no behaviour:
//!
//! 1. `fall` moves every [`Ball`] under gravity and bounces it off the floor. It is declared
//!    `replaces = "physics"`, so while the module is loaded the engine's own physics step does
//!    not run and `fall` runs in its place in the fixed update, at the same point in the order.
//! 2. `controls` runs on the main thread with the engine's API: Space switches the rule
//!    `rules_rust.fall` off and on, so the balls hang in the air and then carry on. The first
//!    time it runs it logs every rule the schedule has.
//! 3. The project's `[rules]` starts the engine's `wind field` off (see `ackee.toml`).

use ackee::prelude::*;

/// Metres per second squared, down.
pub const GRAVITY: f32 = 9.81;

/// A ball the game's own physics moves.
#[derive(Data, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Ball {
    /// Metres from its centre to its surface.
    #[property]
    pub radius: f32,
    /// How much of its speed a bounce keeps, 0 to 1.
    #[property]
    pub bounce: f32,
    /// Its upward speed, metres per second.
    pub velocity: f32,
}

impl Default for Ball {
    fn default() -> Self {
        Self {
            radius: 0.5,
            bounce: 0.7,
            velocity: 0.0,
        }
    }
}

/// Whether `controls` has listed the rules yet.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Listed {
    pub done: bool,
}

/// One step of a ball over a floor at height 0: the new height and upward speed. Below the
/// floor it is put back on it and its speed turned up, keeping `bounce` of it; a bounce too
/// small to see stops it.
pub fn step(height: f32, velocity: f32, radius: f32, bounce: f32, dt: f32) -> (f32, f32) {
    let velocity = velocity - GRAVITY * dt;
    let height = height + velocity * dt;
    if height >= radius {
        return (height, velocity);
    }
    let up = -velocity * bounce;
    (radius, if up < 0.5 { 0.0 } else { up })
}

/// The game's physics, in place of the engine's.
#[system(stage = fixed_update, parallel, replaces = "physics")]
fn fall(ctx: &SystemCtx, mut balls: Query<(&mut Transform, &mut Ball)>) {
    let dt = ctx.delta_seconds();
    for (at, ball) in balls.iter() {
        let (height, velocity) = step(
            at.translation.y,
            ball.velocity,
            ball.radius,
            ball.bounce,
            dt,
        );
        at.translation.y = height;
        ball.velocity = velocity;
    }
}

/// Space switches `fall` off and on; the first run lists the schedule's rules.
#[system(stage = update, main_thread)]
fn controls(ctx: &SystemCtx, mut listed: ResMut<Listed>) {
    let mut engine = ctx.engine();
    if !engine.has_rules() {
        return;
    }
    if !listed.done {
        listed.done = true;
        let rules = engine.rules();
        engine.log(
            LogLevel::Info,
            format!("{} rules: {}", rules.len(), rules.join(", ")),
        );
        let physics = engine.rule_state("physics");
        engine.log(
            LogLevel::Info,
            format!("the engine's physics: {physics:?}"),
        );
    }
    if engine.key_pressed(Key::Space) {
        let on = engine.rule_state("rules_rust.fall") != Some(RuleState::On);
        engine.set_rule_enabled("rules_rust.fall", on);
        engine.log(
            LogLevel::Info,
            if on {
                "the balls fall again"
            } else {
                "the balls hang"
            },
        );
    }
}

ackee::module!(
    "rules_rust",
    [],
    data: [Ball],
    resources: [Listed],
    systems: [fall, controls],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ball_falls_bounces_lower_and_comes_to_rest() {
        let (mut height, mut velocity) = (4.0, 0.0);
        let mut peaks = Vec::new();
        let mut rising = false;
        for _ in 0..60 * 20 {
            let (h, v) = step(height, velocity, 0.3, 0.7, 1.0 / 60.0);
            if rising && v <= 0.0 {
                peaks.push(h);
            }
            rising = v > 0.0;
            (height, velocity) = (h, v);
        }
        assert!(peaks.len() >= 2, "{peaks:?}");
        assert!(
            peaks.windows(2).all(|p| p[1] < p[0]),
            "lower each time: {peaks:?}"
        );
        assert_eq!((height, velocity), (0.3, 0.0), "at rest on the floor");
    }

    #[test]
    fn a_ball_never_sinks_into_the_floor() {
        let (height, velocity) = step(0.31, -20.0, 0.3, 0.5, 1.0 / 60.0);
        assert_eq!(height, 0.3);
        assert!(velocity > 0.0);
    }
}
