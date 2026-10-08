//! Phase 45 behaviour sample in Rust: a hound in a mill yard, and the player it hunts.
//! `samples/hound_cpp` implements the same components in C++20; both run the shared scene in
//! `samples/hound_assets` and behave identically, number for number.
//!
//! What the hound decides is not here. It is a behaviour graph
//! (`hound_assets/ai/hound.behaviour.ron`) that walks between two posts, goes to look where it
//! last sensed something, runs at what it sees and bites what it reaches, fed by the engine's
//! perception: sight in a cone the mill can block, the player's sprinting heard across the
//! yard, three seconds of memory. This module plays the parts the graph hands to gameplay: the
//! player's movement and noise, and the hound's `bite` task, which costs the player health.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code moves in straight lines with the same arithmetic in the same order and
//! keeps every value that carries across a frame in a property or a global.

use ackee::prelude::*;

/// Metres a second walking, and sprinting.
const WALK: f32 = 4.0;
const SPRINT: f32 = 7.0;
/// Seconds between a sprint's footfalls, each a noise this many metres loud.
const FOOTFALL: f32 = 0.4;
const FOOTFALL_LOUDNESS: f32 = 14.0;
/// Health a bite takes.
const BITE: f64 = 25.0;
/// Where the player starts, and comes back to when the hound has had it.
const START: Vec3 = Vec3::new(0.0, 1.0, 13.0);

/// Walks and sprints by the move axes; a sprint is heard.
#[derive(Component, Debug, Default)]
pub struct Player {
    #[property]
    footfall: f32,
}

impl Behaviour for Player {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        if ctx.global("health") <= 0.0 {
            let mut transform = ctx.transform();
            transform.translation = START;
            ctx.set_transform(&transform);
            ctx.set_global("health", 100.0);
            ctx.set_global("deaths", ctx.global("deaths") + 1.0);
            self.footfall = 0.0;
            return;
        }
        let forward = ctx.axis("MoveForward");
        let right = ctx.axis("MoveRight");
        let sprint = ctx.action_down("Sprint");
        let direction = Vec3::new(right, 0.0, -forward);
        let length = direction.length();
        if length <= 0.0 {
            self.footfall = 0.0;
            return;
        }
        let speed = if sprint { SPRINT } else { WALK };
        let desired = direction * (speed * step / length.max(1.0));
        ctx.move_character(desired, step);
        if !sprint {
            self.footfall = 0.0;
            return;
        }
        self.footfall -= step;
        if self.footfall <= 0.0 {
            let me = ctx.entity();
            let at = ctx.transform().translation;
            ctx.report_noise(at, FOOTFALL_LOUDNESS, Some(me));
            self.footfall = FOOTFALL;
        }
    }
}

/// Plays the hound's `bite` task, and writes down where the hound is and what it hunts for
/// the parity run.
#[derive(Component, Debug, Default)]
pub struct Hound {
    #[property]
    bites: i32,
}

impl Behaviour for Hound {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        let me = ctx.entity();
        if ctx.behaviour_task(me).as_deref() == Some("bite") {
            self.bites += 1;
            ctx.set_global("bites", f64::from(self.bites));
            ctx.set_global("health", ctx.global("health") - BITE);
            ctx.finish_behaviour_task(me, "bite", true);
        }
        let at = ctx.transform().translation;
        ctx.set_global("hound_x", f64::from(at.x));
        ctx.set_global("hound_z", f64::from(at.z));
        let hunting = ctx.blackboard_entity(me, "target").is_some();
        ctx.set_global("hound_hunting", if hunting { 1.0 } else { 0.0 });
        let curious = ctx.blackboard_is_set(me, "last_sensed");
        ctx.set_global("hound_curious", if curious { 1.0 } else { 0.0 });
    }
}

ackee::module!("hound_rust", [Player, Hound]);
