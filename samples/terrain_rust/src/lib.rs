//! Phase 12 terrain sample in Rust: a walk on a two-kilometer island. `samples/terrain_cpp`
//! implements the same components in C++20; both run the shared scene in
//! `samples/terrain_assets` and behave identically.
//!
//! The island's ground is a streamed heightfield with grass and palms on it. The walker's
//! footsteps follow the splat layer it stands on (`terrain_layer_at`), the heads-up display
//! reads the ground under it (`terrain_height_at`), and six boulders roll down the hill and
//! start again from the top when they come to rest or reach the sea.
//!
//! Controls: WASD / arrows to walk, Space to jump, Q/E to orbit the camera.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code uses sin and cos rather than quaternion helpers and keeps every value
//! that carries across a frame in a property.

use ackee::prelude::*;

/// The water surface in meters, as the level places the sea plane.
const SEA_LEVEL: f32 = 12.0;
/// Meters walked between footsteps.
const STRIDE: f32 = 2.1;
/// How long a boulder may rest before it goes back to the top, in seconds.
const BOULDER_REST: f32 = 4.0;

/// Walks the island, jumps, and plays a footstep for the ground it is on.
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
    /// Meters walked since the last footstep.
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
        // Movement is relative to the camera's orbit angle (published by IslandCamera).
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
            self.footstep(ctx, after);
        }

        // The ground the walker is on, for the heads-up display.
        if let Some(layer) = ctx.terrain_layer_at(after.x, after.z) {
            ctx.set_global("surface", f64::from(layer.index));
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
    /// One footstep, in the voice of the ground underfoot.
    fn footstep(&mut self, ctx: &mut Context<'_>, at: Vec3) {
        let sound = match ctx.terrain_layer_at(at.x, at.z) {
            // Dirt is the gravel of the higher slopes, so it steps like rock.
            Some(layer) => match layer.name.as_str() {
                "sand" => "sounds/step_sand.wav",
                "rock" | "dirt" => "sounds/step_rock.wav",
                _ => "sounds/step_grass.wav",
            },
            // Off the terrain or on a tile that hasn't streamed in: no step to hear.
            None => return,
        };
        ctx.play_sound(sound, 0.7);
        ctx.set_global("steps", ctx.global("steps") + 1.0);
    }
}

/// Orbits the walker at a distance, staying above the ground.
#[derive(Component, Debug)]
pub struct IslandCamera {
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

impl Default for IslandCamera {
    fn default() -> Self {
        Self {
            distance: 11.0,
            height: 5.0,
            orbit_degrees_per_second: 70.0,
            smoothing: 5.0,
            yaw: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for IslandCamera {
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
        // Don't let a hill (or the sea bed) come between the camera and the walker.
        let floor = ctx
            .terrain_height_at(position.x, position.z)
            .unwrap_or(SEA_LEVEL)
            .max(SEA_LEVEL);
        position.y = position.y.max(floor + 2.0);

        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(focus, Vec3::Y);
        ctx.set_transform(&camera);
        ctx.set_global("camera_yaw", f64::from(self.yaw));
    }
}

/// A boulder that rolls down the hill and climbs back to where it started once it has come
/// to rest or reached the sea.
#[derive(Component, Debug)]
pub struct Boulder {
    #[property]
    start: Vec3,
    #[property]
    resting: f32,
    #[property]
    initialized: bool,
}

impl Default for Boulder {
    fn default() -> Self {
        Self {
            start: Vec3::ZERO,
            resting: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for Boulder {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.initialized {
            self.start = ctx.transform().translation;
            self.initialized = true;
        }
        let me = ctx.entity();
        let speed = ctx.velocity(me).map_or(0.0, |v| v.length());
        self.resting = if speed < 0.5 { self.resting + dt } else { 0.0 };

        let position = ctx.transform().translation;
        if self.resting >= BOULDER_REST || position.y < SEA_LEVEL + 0.5 {
            let back = Transform {
                translation: self.start,
                ..Transform::default()
            };
            ctx.set_transform(&back);
            ctx.set_velocity(me, Vec3::ZERO);
            self.resting = 0.0;
            ctx.set_global("rolls", ctx.global("rolls") + 1.0);
        }
    }
}

/// The heads-up display: the ground underfoot, the steps taken and the boulders sent off.
#[derive(Component, Debug, Default)]
pub struct IslandHud {
    #[property]
    shown_steps: f32,
}

impl Behaviour for IslandHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let steps = ctx.global("steps") as i32;
        let rolls = ctx.global("rolls") as i32;
        let surface = ["SAND", "GRASS", "DIRT", "ROCK"][(ctx.global("surface") as usize).min(3)];
        let ground = ctx
            .find_entity("Walker")
            .and_then(|walker| ctx.transform_of(walker))
            .and_then(|t| ctx.terrain_height_at(t.translation.x, t.translation.z))
            .unwrap_or(0.0) as i32;

        if steps as f32 != self.shown_steps {
            self.shown_steps = steps as f32;
            ctx.set_status(&format!("{steps} steps on the island"));
        }

        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 420.0, 64.0),
            Color::rgba(0.0, 0.0, 0.0, 0.4),
        );
        ctx.ui_text(
            Vec2::new(40.0, 32.0),
            34.0,
            &format!("{surface}  {ground} M  {steps} STEPS  {rolls} ROLLS"),
            Color::rgb(1.0, 0.95, 0.8),
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(screen.x - 24.0, screen.y - 44.0),
            22.0,
            "WASD walk   Space jump   Q/E camera",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Right,
        );
    }
}

ackee::module!("terrain_rust", [Walker, IslandCamera, Boulder, IslandHud]);
