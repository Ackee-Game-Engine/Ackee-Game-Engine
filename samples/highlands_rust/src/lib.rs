//! Phase 51 highlands sample in Rust: a walk up a generated valley. `samples/highlands_cpp`
//! implements the same components in C++20; both run the shared scene in
//! `samples/highlands_assets` and behave identically.
//!
//! The valley is 8 × 8 km built from a generator graph, a road, painting rules and a forest
//! scatter (none of its tiles are committed). The walker follows the road; every stride it
//! asks which biome it is in (`terrain_biome_at`) and how many ferns the forest's runtime
//! scatter layer grows within five metres (`terrain_scatter_near`), and the camera follows.
//!
//! Controls: WASD / arrows to walk, Space to jump, Q/E to orbit the camera.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code uses sin and cos rather than quaternion helpers and keeps every value
//! that carries across a frame in a property.

use ackee::prelude::*;

/// Metres walked between looks at the ground.
const STRIDE: f32 = 2.0;
/// How far around the walker it counts ferns, in metres.
const FERN_REACH: f32 = 5.0;

/// Walks the valley, jumps, and notes the biome and the ferns around it every stride.
#[derive(Component, Debug)]
pub struct Walker {
    #[property]
    move_speed: f32,
    #[property]
    jump_speed: f32,
    #[property]
    gravity: f32,
    #[property]
    vertical_velocity: f32,
    #[property]
    grounded: bool,
    /// Metres walked since the last look.
    #[property]
    stride: f32,
}

impl Default for Walker {
    fn default() -> Self {
        Self {
            move_speed: 6.0,
            jump_speed: 6.5,
            gravity: 20.0,
            vertical_velocity: 0.0,
            grounded: false,
            stride: 0.0,
        }
    }
}

impl Behaviour for Walker {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        // Movement is relative to the camera's orbit angle (published by HighlandsCamera).
        let yaw = ctx.global("camera_yaw") as f32;
        let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        let mut direction = forward * ctx.axis("MoveForward") + right * ctx.axis("MoveRight");
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }

        self.vertical_velocity -= self.gravity * dt;
        if self.grounded && ctx.action_pressed("Jump") {
            self.vertical_velocity = self.jump_speed;
        }

        let before = ctx.transform().translation;
        let desired =
            direction * (self.move_speed * dt) + Vec3::new(0.0, self.vertical_velocity * dt, 0.0);
        if let Some(movement) = ctx.move_character(desired, dt) {
            self.grounded = movement.grounded;
            if self.grounded && self.vertical_velocity < 0.0 {
                // Keep a little push into the ground, so slopes don't bounce the character.
                self.vertical_velocity = -1.0;
            }
        }
        let after = ctx.transform().translation;

        if direction.length() > 0.01 {
            let facing = (-direction.x).atan2(-direction.z);
            ctx.transform_mut().rotation = Quat::from_rotation_y(facing);
        }

        let walked = Vec3::new(after.x - before.x, 0.0, after.z - before.z).length();
        self.stride += walked;
        if self.grounded && self.stride >= STRIDE {
            self.stride = 0.0;
            self.look_around(ctx, after);
        }
        let me = ctx.entity();
        let clip = if self.grounded && walked > 0.001 {
            "Walk"
        } else {
            "Idle"
        };
        ctx.play_animation(me, clip, 0.2, true);
    }
}

impl Walker {
    /// The biome underfoot and the ferns within reach, into the globals the report records.
    fn look_around(&mut self, ctx: &mut Context<'_>, at: Vec3) {
        let biome = ctx
            .terrain_biome_at(at)
            .map_or(-1.0, |b| f64::from(b.index));
        ctx.set_global("biome", biome);
        let ferns = ctx.terrain_scatter_near("ferns", at, FERN_REACH).len();
        ctx.set_global("ferns", ferns as f64);
        ctx.set_global("steps", ctx.global("steps") + 1.0);
    }
}

/// Follows the walker at a distance, staying above the ground.
#[derive(Component, Debug)]
pub struct HighlandsCamera {
    #[property]
    distance: f32,
    #[property]
    height: f32,
    #[property]
    orbit_degrees_per_second: f32,
    #[property]
    smoothing: f32,
    #[property]
    yaw: f32,
    #[property]
    initialized: bool,
}

impl Default for HighlandsCamera {
    fn default() -> Self {
        Self {
            distance: 12.0,
            height: 5.0,
            orbit_degrees_per_second: 70.0,
            smoothing: 5.0,
            yaw: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for HighlandsCamera {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(walker) = ctx.find_entity("Walker") else {
            return;
        };
        let Some(target) = ctx.transform_of(walker) else {
            return;
        };
        self.yaw += ctx.axis("CameraOrbit") * self.orbit_degrees_per_second.to_radians() * dt;

        let focus = target.translation + Vec3::new(0.0, 1.6, 0.0);
        let desired = target.translation
            + Vec3::new(
                self.yaw.sin() * self.distance,
                self.height,
                self.yaw.cos() * self.distance,
            );
        let current = ctx.transform().translation;
        let mut position = if self.initialized {
            current + (desired - current) * (self.smoothing * dt).min(1.0)
        } else {
            self.initialized = true;
            desired
        };
        // Don't let a hill come between the camera and the walker.
        if let Some(ground) = ctx.terrain_height_at(position.x, position.z) {
            position.y = position.y.max(ground + 2.0);
        }

        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(focus, Vec3::Y);
        ctx.set_transform(&camera);
        ctx.set_global("camera_yaw", f64::from(self.yaw));
    }
}

ackee::module!("highlands_rust", [Walker, HighlandsCamera]);
