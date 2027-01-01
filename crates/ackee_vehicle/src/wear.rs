//! What a step's work does to a vehicle: tyres and brakes warm and wear, and what was hit or driven
//! too hard is harmed.

use ackee_core::math::Vec3;

use crate::drive::RPM;
use crate::{Spec, State};

/// Warms, cools and wears what the last `dt` seconds worked, in air of `air` degrees at `speed`
/// metres a second.
pub fn wear(spec: &Spec<'_>, state: &mut State, air: f32, speed: f32, dt: f32) {
    let brakes = &spec.dynamics.brakes;
    let speed = speed.abs();
    for (i, wheel) in state.wheels.iter_mut().enumerate() {
        let tyre = spec.tyre(i);
        let (slid, rolled, braked) = (wheel.slid, wheel.rolled, wheel.braked);
        (wheel.slid, wheel.rolled, wheel.braked) = (0.0, 0.0, 0.0);
        let condition = &mut wheel.tyre;
        // Half of the sliding warms the ground.
        let crosses = tyre.conduction * (condition.tread - condition.body) * dt;
        let lost = (tyre.cooling + tyre.cooling_by_speed * speed) * (condition.tread - air) * dt;
        condition.tread += (0.5 * slid - crosses - lost) / tyre.tread_heat;
        condition.body += (rolled + crosses) / tyre.body_heat;
        // A tyre past its best wears faster.
        let hot = ((condition.tread - tyre.best_heat) / tyre.heat_width).max(0.0);
        condition.wear =
            (condition.wear + slid * (1.0 + hot * hot) / (tyre.life * 1e6)).clamp(0.0, 1.0);
        let lost =
            (brakes.cooling + brakes.cooling_by_speed * speed) * (wheel.brake_heat - air) * dt;
        wheel.brake_heat += (braked - lost) / brakes.heat_capacity.max(1.0);
    }
    let ground = std::mem::take(&mut state.ground);
    let Some(damage) = &spec.dynamics.damage else {
        return;
    };
    let most = spec.desc.engine.max_rpm.max(1.0);
    let over = (state.engine * RPM / most - 1.06).max(0.0);
    harm(&mut state.engine_harm, over * 4.0 * dt * damage.overuse);
    harm(
        &mut state.gearbox_harm,
        0.02 * ground as f32 * damage.overuse,
    );
}

fn harm(what: &mut f32, more: f32) {
    *what = (*what + more).clamp(0.0, 1.0);
}

/// Harms what an impact hit. `at` is where, in the chassis's space, and `change` the metres a
/// second it changed the whole vehicle's speed by. Answers how bad it was, 0 to 1.
pub fn impact(spec: &Spec<'_>, state: &mut State, at: Vec3, change: f32) -> f32 {
    let Some(damage) = &spec.dynamics.damage else {
        return 0.0;
    };
    let range = (damage.wrecked - damage.harmless).max(0.1);
    let bad = ((change - damage.harmless) / range).clamp(0.0, 1.0);
    if bad <= 0.0 {
        return 0.0;
    }
    for (desc, wheel) in spec.desc.wheels.iter().zip(&mut state.wheels) {
        let near = (1.0 - (Vec3::from_array(desc.position) - at).length() / 1.3).max(0.0);
        harm(&mut wheel.harm, 1.5 * bad * near);
    }
    // Wings and floors are at its ends; what is heavy is further in.
    let ends = (at.z.abs() / (0.5 * spec.wheelbase()).max(0.3)).min(1.0);
    harm(&mut state.aero_harm, bad * ends);
    harm(&mut state.engine_harm, bad * bad * 0.6);
    harm(&mut state.gearbox_harm, bad * bad * 0.4);
    bad
}
