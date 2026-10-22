//! Phase 46 vehicle sample in Rust: a buggy on the island. `samples/buggy_cpp` implements the
//! same components in C++20; both run `samples/terrain_assets/buggy.ron` and behave
//! identically, number for number.
//!
//! The driving is the engine's: the buggy's `vehicle` section is solved in the physics step.
//! This module hands it the player's throttle, steering and handbrake each fixed step, draws
//! its wheels where the physics puts them, follows it with the camera, and gives it its
//! sounds: an engine synthesized from the revs and the throttle (Phase 64's `engine.synth.ron`,
//! with a backfire at each change of gear), Phase 40's tyres with the speed, a skid when they
//! slide and a thump when it lands.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code does the same arithmetic in the same order and keeps every value that
//! carries across a frame in a property or a global.

use ackee::prelude::*;

/// Seconds off the ground that make the next touch a landing.
const AIRBORNE: f32 = 0.25;
/// How each sound is heard: from a couple of metres to most of a valley.
const NEAR: f32 = 2.0;
const FAR: f32 = 80.0;

fn spatial(looping: bool) -> Spatial {
    Spatial {
        min_distance: NEAR,
        max_distance: FAR,
        looping,
        ..Spatial::default()
    }
}

/// Drives the buggy and gives it its wheels and sounds.
#[derive(Component, Debug, Default)]
pub struct Buggy {
    #[property]
    air: f32,
    #[property]
    started: bool,
    /// The gear last tick, for the backfire at a change.
    #[property]
    gear: i32,
    engine: SynthHandle,
    rolling: Sound,
    skid: Sound,
}

impl Behaviour for Buggy {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        let me = ctx.entity();
        let input = VehicleInput {
            throttle: ctx.axis("Throttle"),
            brake: 0.0,
            steer: ctx.axis("Steer"),
            handbrake: ctx.action_down("Handbrake"),
        };
        ctx.set_vehicle_input(me, input);
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let Some(state) = ctx.vehicle_state(me) else {
            return;
        };
        let at = ctx.transform().translation;
        if !self.started {
            self.started = true;
            self.engine = ctx
                .play_synth_at("engine.synth.ron", at, 0.8)
                .unwrap_or_default();
            self.gear = state.gear;
            self.rolling = ctx.play_sound_at("sounds/tyres_roll.flac", at, 0.0, spatial(true));
            self.skid = ctx.play_sound_at("sounds/tyres_skid.flac", at, 0.0, spatial(true));
            for sound in [self.rolling, self.skid] {
                ctx.attach_sound(sound, me);
            }
        }

        // The wheels, where the physics put them.
        let mut sliding = 0;
        for index in 0..state.wheel_count {
            let Some(wheel) = ctx.vehicle_wheel(me, index) else {
                continue;
            };
            if wheel.sliding && wheel.contact {
                sliding += 1;
            }
            if let Some(body) = ctx.find_entity(&format!("Wheel{index}")) {
                let scale = ctx.transform_of(body).map_or(Vec3::ONE, |t| t.scale);
                ctx.set_transform_of(
                    body,
                    &Transform {
                        translation: wheel.position,
                        rotation: wheel.rotation,
                        scale,
                    },
                );
            }
        }

        // The engine, synthesized from the revs and the throttle where the buggy is, with a
        // backfire when the gear changes; the tyres with the speed while on the ground, and a
        // skid while any slides.
        ctx.set_synth_position(self.engine, at);
        ctx.set_synth_parameter(self.engine, "rpm", state.rpm);
        ctx.set_synth_parameter(self.engine, "throttle", ctx.axis("Throttle").abs());
        if state.gear != self.gear {
            self.gear = state.gear;
            ctx.fire_synth_trigger(self.engine, "backfire");
            ctx.set_global("backfires", ctx.global("backfires") + 1.0);
        }
        let grounded = state.wheels_on_ground > 0;
        let roll = if grounded {
            (state.speed.abs() / 25.0).min(1.0) * 0.6
        } else {
            0.0
        };
        ctx.set_loop_volume(self.rolling, roll);
        let skid = sliding as f32 / state.wheel_count.max(1) as f32;
        ctx.set_loop_volume(self.skid, skid * 0.8);

        // A landing: back on its wheels after long enough in the air.
        if state.wheels_on_ground == 0 {
            self.air += dt;
            ctx.set_global("airborne", ctx.global("airborne") + 1.0);
        } else {
            if self.air >= AIRBORNE {
                let thump = (self.air * 0.8).min(1.0);
                ctx.play_sound_at("sounds/land.flac", at, thump, spatial(false));
                ctx.set_global("landings", ctx.global("landings") + 1.0);
            }
            self.air = 0.0;
        }
        if sliding > 0 {
            ctx.set_global("skidding", ctx.global("skidding") + 1.0);
        }
        let top = f64::from(state.speed.abs());
        if top > ctx.global("top_speed") {
            ctx.set_global("top_speed", top);
        }
        ctx.set_global("gear", f64::from(state.gear));
    }
}

/// Follows the buggy from behind and above.
#[derive(Component, Debug, Default)]
pub struct ChaseCamera;

impl Behaviour for ChaseCamera {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let Some(buggy) = ctx.find_entity("Buggy").and_then(|b| ctx.transform_of(b)) else {
            return;
        };
        let behind = buggy.rotation * Vec3::new(0.0, 0.0, 9.0);
        let position = buggy.translation + Vec3::new(behind.x, 3.5, behind.z);
        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(buggy.translation + Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
        ctx.set_transform(&camera);
    }
}

ackee::module!("buggy_rust", [Buggy, ChaseCamera]);
