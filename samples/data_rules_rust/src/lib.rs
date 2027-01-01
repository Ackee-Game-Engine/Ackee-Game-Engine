//! The data rules sample (ABI 1.59) in Rust: functions in code, rules in a file.
//!
//! The module has no system and no behaviour. It offers three functions, and the scene's rules
//! file (`samples/data_rules_assets/level.data_rules.ron`, ADR 0159) says when each is called,
//! for which entities and with what numbers. It is the triggers sample's game, with its wiring
//! in data: change the file and the game changes, with no build.

use ackee::prelude::*;

/// A body whose landings count, and how many it has had.
#[derive(Data, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Ball {
    #[property]
    pub landings: u32,
}

/// The brightness `dt` seconds later, on its way to `resting`.
pub fn faded(lumens: f32, resting: f32, kept_per_second: f32, dt: f32) -> f32 {
    resting + (lumens - resting) * kept_per_second.powf(dt)
}

/// Sets the light the rule is for.
#[rule_function]
fn set_light(ctx: &mut Context, lumens: f32) {
    let entity = ctx.entity();
    let Some(light) = ctx.get_mut::<PointLight>(entity) else {
        return;
    };
    let before = std::mem::replace(&mut light.intensity, lumens);
    ctx.log(
        LogLevel::Info,
        format!("light: {before:.0} to {lumens:.0} lm"),
    );
}

/// Counts a landing of the ball the rule is for, and raises `announce` for the world.
#[rule_function]
fn count_landing(ctx: &mut Context, announce: &str) {
    let entity = ctx.entity();
    if let Some(ball) = ctx.get_mut::<Ball>(entity) {
        ball.landings += 1;
    }
    ctx.send_event(None, announce, &());
}

/// Takes the light the rule is for towards `resting`.
#[rule_function]
fn fade_light(ctx: &mut Context, resting: f32, kept_per_second: f32) {
    let (entity, dt) = (ctx.entity(), ctx.delta_seconds());
    if let Some(light) = ctx.get_mut::<PointLight>(entity) {
        light.intensity = faded(light.intensity, resting, kept_per_second, dt);
    }
}

ackee::module!(
    "data_rules_rust",
    [],
    data: [Ball],
    functions: [set_light, count_landing, fade_light],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_fades_to_resting() {
        let mut lumens = 2400.0;
        for _ in 0..60 {
            lumens = faded(lumens, 200.0, 0.2, 1.0 / 60.0);
        }
        assert!((lumens - 640.0).abs() < 1.0, "{lumens}");
        assert!((faded(200.0, 200.0, 0.2, 1.0) - 200.0).abs() < 1e-3);
    }
}
