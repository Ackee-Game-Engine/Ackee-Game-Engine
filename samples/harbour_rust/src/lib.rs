//! Phase 52 harbour sample in Rust: a swim out to a dinghy while a storm raises the sea.
//! `samples/harbour_cpp` implements the same components in C++20; both run the shared scene in
//! `samples/harbour_assets` and behave identically.
//!
//! The sailor walks off the quay into the harbour, swims (the physics takes over its vertical
//! movement in deep water) and pushes the dinghy. The harbour master calls in the storm a second
//! in; the sea's waves follow the weather's wind, so they rise as it blows. Every tick it
//! records the sea's height at the harbour mouth and the highest it has been, and the camera
//! keeps above the waves.
//!
//! Controls: WASD / arrows to walk and swim, Space to jump, Q/E to orbit the camera.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code uses sin and cos rather than quaternion helpers and keeps every value
//! that carries across a frame in a property.

use ackee::prelude::*;

/// Where the harbour master watches the sea: the middle of the breakwater's mouth.
const MOUTH: Vec3 = Vec3::new(0.0, 0.0, -60.0);
/// The tick the storm is called on.
const STORM_TICK: u32 = 60;
/// Seconds the storm takes to come in.
const STORM_SECONDS: f32 = 4.0;

/// Walks the quay and swims the harbour, pushing whatever floats in its way.
#[derive(Component, Debug)]
pub struct Sailor {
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
}

impl Default for Sailor {
    fn default() -> Self {
        Self {
            move_speed: 6.0,
            jump_speed: 6.5,
            gravity: 20.0,
            vertical_velocity: 0.0,
            grounded: false,
        }
    }
}

impl Behaviour for Sailor {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        // Movement is relative to the camera's orbit angle (published by HarbourCamera).
        let yaw = ctx.global("camera_yaw") as f32;
        let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        let mut direction = forward * ctx.axis("MoveForward") + right * ctx.axis("MoveRight");
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }

        let me = ctx.entity();
        let swimming = ctx.in_water(me);
        if swimming {
            // The water holds the sailor up: no fall builds while swimming.
            self.vertical_velocity = 0.0;
            self.grounded = false;
        } else {
            self.vertical_velocity -= self.gravity * dt;
            if self.grounded && ctx.action_pressed("Jump") {
                self.vertical_velocity = self.jump_speed;
            }
        }

        let desired =
            direction * (self.move_speed * dt) + Vec3::new(0.0, self.vertical_velocity * dt, 0.0);
        if let Some(movement) = ctx.move_character(desired, dt) {
            self.grounded = movement.grounded;
            if self.grounded && self.vertical_velocity < 0.0 {
                self.vertical_velocity = -1.0;
            }
        }

        if direction.length() > 0.01 {
            let facing = (-direction.x).atan2(-direction.z);
            ctx.transform_mut().rotation = Quat::from_rotation_y(facing);
        }

        ctx.set_global("swimming", if swimming { 1.0 } else { 0.0 });
        if swimming && direction.length() > 0.01 {
            ctx.set_global("strokes", ctx.global("strokes") + 1.0);
        }
    }
}

/// Calls the storm in and keeps the log: the sea at the mouth, its peak, and where the dinghy
/// has been pushed to.
#[derive(Component, Debug, Default)]
pub struct Harbourmaster {
    #[property]
    ticks: u32,
}

impl Behaviour for Harbourmaster {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks == STORM_TICK && ctx.set_weather_preset("storm", STORM_SECONDS) {
            ctx.set_global("storm", 1.0);
        }
        if let Some(sea) = ctx.water_height_at(MOUTH) {
            ctx.set_global("sea", f64::from(sea));
            if f64::from(sea) > ctx.global("peak") {
                ctx.set_global("peak", f64::from(sea));
            }
        }
        if let Some(dinghy) = ctx.find_entity("Dinghy")
            && let Some(at) = ctx.transform_of(dinghy)
        {
            ctx.set_global("dinghy_z", f64::from(at.translation.z));
        }
    }
}

/// Follows the sailor at a distance, staying above the quay and the waves.
#[derive(Component, Debug)]
pub struct HarbourCamera {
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

impl Default for HarbourCamera {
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

impl Behaviour for HarbourCamera {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(sailor) = ctx.find_entity("Sailor") else {
            return;
        };
        let Some(target) = ctx.transform_of(sailor) else {
            return;
        };
        self.yaw += ctx.axis("CameraOrbit") * self.orbit_degrees_per_second.to_radians() * dt;

        let focus = target.translation + Vec3::new(0.0, 1.2, 0.0);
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
        // Keep the lens out of the waves.
        if let Some(sea) = ctx.water_height_at(position) {
            position.y = position.y.max(sea + 1.5);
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

ackee::module!("harbour_rust", [Sailor, Harbourmaster, HarbourCamera]);
