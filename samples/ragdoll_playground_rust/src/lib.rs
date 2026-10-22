//! The ragdoll playground in Rust. `samples/ragdoll_playground_cpp` implements the same
//! components in C++20; both run the shared scene in `samples/ragdoll_playground_assets` and
//! behave identically.
//!
//! Controls: A/D and W/S (or the arrows) aim, Space shoots a ball, K knocks every dummy down
//! and G gets them up. The dummies are powered ragdolls: a hit puts the body above the spine
//! into ragdoll for a moment, a knockdown drops the whole body, and they get up by
//! themselves after a while. A rope bridge of revolute joints carries a crate, a prismatic
//! elevator rides up and down on a motor, and a cannon fires small fast balls at a thin screen
//! that continuous collision detection keeps them from passing. In the far corner a wall is
//! struck once and breaks (Phase 62), and a soft crate drops, squashes and is tossed. Across
//! the floor a crowd of robots drawn from vertex animation textures starts waving, and the
//! dusk post effect deepens (Phase 63).
//!
//! The aim uses sines and cosines rather than quaternion rotation so the C++ and Rust versions
//! compute the same bits.

use ackee::prelude::*;

/// Aims from the camera and shoots balls, putting hit dummies into a partial ragdoll.
#[derive(Component, Debug)]
pub struct Shooter {
    /// Degrees left of -Z and above the horizon.
    #[property]
    yaw_degrees: f32,
    #[property]
    pitch_degrees: f32,
    /// Degrees per second the aim turns at full stick.
    #[property]
    aim_speed: f32,
    #[property]
    ball_speed: f32,
    /// Newton-seconds a hit gives the bone it lands on.
    #[property]
    impulse: f32,
    /// The ball spawned last frame: its body exists now, so it gets its speed.
    #[property]
    pending_ball: Entity,
    #[property]
    pending_velocity: Vec3,
}

impl Default for Shooter {
    fn default() -> Self {
        Self {
            yaw_degrees: 0.0,
            pitch_degrees: -12.0,
            aim_speed: 45.0,
            ball_speed: 25.0,
            impulse: 12.0,
            pending_ball: Entity::default(),
            pending_velocity: Vec3::ZERO,
        }
    }
}

/// The world direction for a yaw (left of -Z) and a pitch (above the horizon), in degrees.
fn aim_direction(yaw_degrees: f32, pitch_degrees: f32) -> Vec3 {
    let (yaw, pitch) = (yaw_degrees.to_radians(), pitch_degrees.to_radians());
    Vec3::new(
        -yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    )
}

impl Behaviour for Shooter {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.yaw_degrees -= ctx.axis("AimX") * self.aim_speed * dt;
        self.pitch_degrees =
            (self.pitch_degrees + ctx.axis("AimY") * self.aim_speed * dt).clamp(-40.0, 30.0);

        if ctx.is_alive(self.pending_ball) {
            ctx.set_velocity(self.pending_ball, self.pending_velocity);
            self.pending_ball = Entity::default();
        }

        if ctx.action_pressed("Fire") {
            let origin = ctx.transform().translation;
            let direction = aim_direction(self.yaw_degrees, self.pitch_degrees);
            let ball = ctx.spawn_prefab(
                "prefabs/ball.ron",
                &Transform {
                    translation: origin + direction * 1.5,
                    ..Default::default()
                },
            );
            self.pending_ball = ball;
            self.pending_velocity = direction * self.ball_speed;
            ctx.set_global("shots", ctx.global("shots") + 1.0);

            // A shot that would land on a ragdoll bone reacts at once: that part of the body
            // goes loose and takes the hit.
            if let Some(shot) = ctx.raycast_bone(origin, direction, 100.0, None, LayerMask::ALL)
                && let Some(bone) = shot.bone
            {
                let target = shot.hit.entity;
                ctx.ragdoll_set_mode(
                    target,
                    RagdollMode::Partial {
                        root_bone: "spine".into(),
                    },
                    0.1,
                );
                ctx.ragdoll_apply_impulse(target, bone, direction * self.impulse, shot.hit.point);
                ctx.set_global("hits", ctx.global("hits") + 1.0);
            }
        }
    }
}

/// A powered ragdoll that takes hits, falls when knocked, and gets back up.
#[derive(Component, Debug)]
pub struct Dummy {
    /// Seconds lying loose before getting up on its own.
    #[property]
    recover_after: f32,
    /// Seconds a hit reaction lasts before the motors take over again.
    #[property]
    reaction_seconds: f32,
    #[property]
    down_seconds: f32,
    #[property]
    reaction_elapsed: f32,
}

impl Default for Dummy {
    fn default() -> Self {
        Self {
            recover_after: 2.5,
            reaction_seconds: 0.6,
            down_seconds: 0.0,
            reaction_elapsed: 0.0,
        }
    }
}

impl Behaviour for Dummy {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let Some(state) = ctx.ragdoll_state(me) else {
            return;
        };
        if ctx.action_pressed("Knock") {
            ctx.ragdoll_set_mode(me, RagdollMode::Dynamic, 0.15);
            self.down_seconds = 0.0;
            ctx.set_global("knockdowns", ctx.global("knockdowns") + 1.0);
            return;
        }
        match state.mode {
            ackee::RagdollModeKind::Dynamic => {
                self.down_seconds += dt;
                if ctx.action_pressed("GetUp") || self.down_seconds >= self.recover_after {
                    ctx.ragdoll_get_up(me, 1.2);
                    ctx.set_global("got_up", ctx.global("got_up") + 1.0);
                }
            }
            ackee::RagdollModeKind::Partial => {
                self.reaction_elapsed += dt;
                if self.reaction_elapsed >= self.reaction_seconds {
                    self.reaction_elapsed = 0.0;
                    ctx.ragdoll_set_mode(me, RagdollMode::Powered, 0.3);
                }
            }
            ackee::RagdollModeKind::Kinematic => {
                // Back on its feet after a get-up: powered again, ready for the next hit.
                if !state.getting_up {
                    ctx.ragdoll_set_mode(me, RagdollMode::Powered, 0.2);
                }
            }
            ackee::RagdollModeKind::Powered => {
                self.reaction_elapsed = 0.0;
            }
        }
    }
}

/// Drives a prismatic joint's motor up and down: `travel` meters every `period` seconds.
#[derive(Component, Debug)]
pub struct Elevator {
    #[property]
    travel: f32,
    #[property]
    period: f32,
    #[property]
    target: f32,
}

impl Default for Elevator {
    fn default() -> Self {
        Self {
            travel: 4.0,
            period: 4.0,
            target: -1.0,
        }
    }
}

impl Behaviour for Elevator {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let phase = (ctx.elapsed() / f64::from(self.period.max(0.01))) as i64;
        let target = if phase % 2 == 1 { self.travel } else { 0.0 };
        if target != self.target {
            let me = ctx.entity();
            if ctx.set_joint_motor_target(me, JointAxis::LinearX, target, 0.0) {
                self.target = target;
            }
        }
    }
}

/// Fires a small fast ball along -Z every `interval` seconds and counts any that pass the
/// screen at `screen_z` (none should, with continuous collision detection).
#[derive(Component, Debug)]
pub struct Cannon {
    #[property]
    speed: f32,
    #[property]
    interval: f32,
    #[property]
    screen_z: f32,
    #[property]
    since_shot: f32,
    /// The bullet fired last frame (given its speed now), then the bullet being watched.
    #[property]
    pending: Entity,
    #[property]
    watched: Entity,
}

impl Default for Cannon {
    fn default() -> Self {
        Self {
            speed: 200.0,
            interval: 0.75,
            screen_z: -6.0,
            since_shot: 0.0,
            pending: Entity::default(),
            watched: Entity::default(),
        }
    }
}

impl Behaviour for Cannon {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.is_alive(self.pending) {
            ctx.set_velocity(self.pending, Vec3::new(0.0, 0.0, -self.speed));
            self.watched = self.pending;
            self.pending = Entity::default();
        }
        if ctx.is_alive(self.watched)
            && let Some(transform) = ctx.transform_of(self.watched)
            && transform.translation.z < self.screen_z - 0.5
        {
            ctx.set_global("tunneled", ctx.global("tunneled") + 1.0);
            self.watched = Entity::default();
        }
        self.since_shot += dt;
        if self.since_shot >= self.interval {
            self.since_shot -= self.interval;
            let muzzle = ctx.transform().translation + Vec3::new(0.0, 0.0, -0.6);
            self.pending = ctx.spawn_prefab(
                "prefabs/bullet.ron",
                &Transform {
                    translation: muzzle,
                    ..Default::default()
                },
            );
            ctx.set_global("bullets", ctx.global("bullets") + 1.0);
        }
    }
}

/// Strikes the destructible it is on once, `at` seconds in, at `offset` from its centre, and
/// counts what breaks.
#[derive(Component, Debug)]
pub struct Wrecker {
    #[property]
    at: f32,
    #[property]
    offset: Vec3,
    #[property]
    radius: f32,
    #[property]
    amount: f32,
    #[property]
    elapsed: f32,
    #[property]
    struck: bool,
}

impl Default for Wrecker {
    fn default() -> Self {
        Self {
            at: 2.0,
            offset: Vec3::new(0.4, 0.6, 0.5),
            radius: 1.4,
            amount: 500.0,
            elapsed: 0.0,
            struck: false,
        }
    }
}

impl Behaviour for Wrecker {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        let me = ctx.entity();
        if !self.struck && self.elapsed >= self.at {
            self.struck = true;
            let point = ctx.transform().translation + self.offset;
            let broke = ctx.destructible_damage(me, point, self.radius, self.amount);
            ctx.set_global("wall_broken", f64::from(broke));
        }
        if let Some(state) = ctx.destructible_state(me) {
            ctx.set_global("pieces_off", f64::from(state.pieces_off));
        }
    }
}

/// Tosses the soft body it is on once, `at` seconds in, and reports its volume, in thousandths
/// of its rest volume.
#[derive(Component, Debug)]
pub struct Jelly {
    #[property]
    at: f32,
    #[property]
    toss: f32,
    #[property]
    elapsed: f32,
    #[property]
    tossed: bool,
}

impl Default for Jelly {
    fn default() -> Self {
        Self {
            at: 3.0,
            toss: 40.0,
            elapsed: 0.0,
            tossed: false,
        }
    }
}

impl Behaviour for Jelly {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        let me = ctx.entity();
        if !self.tossed && self.elapsed >= self.at {
            self.tossed = true;
            let centre = ctx.transform().translation;
            ctx.soft_body_impulse(me, centre, 1.0, Vec3::new(0.0, self.toss, 0.0));
        }
        if let Some(volume) = ctx.soft_body_volume(me) {
            ctx.set_global("jelly_volume", f64::from((volume * 1000.0).round()));
        }
    }
}

/// A crowd of robots drawn from vertex animation textures (Phase 63): `at` seconds in, every
/// member starts waving, a tenth of a second after the one before, and the dusk post effect
/// deepens. Reports the crowd's size and the effect's strength as read back.
#[derive(Component, Debug)]
pub struct Spectators {
    #[property]
    at: f32,
    #[property]
    dusk: f32,
    #[property]
    elapsed: f32,
    #[property]
    cheered: bool,
}

impl Default for Spectators {
    fn default() -> Self {
        Self {
            at: 3.0,
            dusk: 0.6,
            elapsed: 0.0,
            cheered: false,
        }
    }
}

impl Behaviour for Spectators {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        let me = ctx.entity();
        let members = ctx.crowd_member_count(me);
        ctx.set_global("crowd_members", f64::from(members));
        if !self.cheered && self.elapsed >= self.at {
            self.cheered = true;
            for member in 0..members {
                ctx.play_crowd_clip(me, member, "Wave", member as f32 * 0.1, 1.0);
            }
            ctx.set_post_effect_parameter("dusk", "strength", [self.dusk, 0.0, 0.0, 0.0]);
        }
        if let Some(strength) = ctx.post_effect_parameter("dusk", "strength") {
            ctx.set_global("dusk", f64::from((strength[0] * 100.0).round()));
        }
    }
}

ackee::module!(
    "ragdoll_playground_rust",
    [Shooter, Dummy, Elevator, Cannon, Wrecker, Jelly, Spectators]
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aim_points_along_minus_z_and_turns_left_and_up() {
        let straight = aim_direction(0.0, 0.0);
        assert!((straight - Vec3::NEG_Z).length() < 1e-6);
        let left = aim_direction(90.0, 0.0);
        assert!((left - Vec3::NEG_X).length() < 1e-6);
        let up = aim_direction(0.0, 90.0);
        assert!((up - Vec3::Y).length() < 1e-6);
        assert!((aim_direction(30.0, -12.0).length() - 1.0).abs() < 1e-6);
    }
}
