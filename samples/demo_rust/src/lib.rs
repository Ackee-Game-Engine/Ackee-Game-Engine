//! Phase 3 demo gameplay in Rust. `samples/demo_cpp` implements the same components in
//! C++20; both run the shared scene in `samples/demo_assets` and behave identically.
//!
//! Controls: WASD / arrows to move, Space to jump, Q/E to orbit the camera,
//! F5 to save, F9 to load.

use ackee::prelude::*;

/// Walks relative to the camera, jumps, and respawns after falling off the level.
#[derive(Component, Debug)]
pub struct PlayerController {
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
    #[property]
    spawn_point: Vec3,
    #[property]
    initialized: bool,
    /// The local player this character answers to (Phase 60); -1 for every device together, as
    /// a single-player game reads input.
    #[property]
    player: i32,
}

impl Default for PlayerController {
    fn default() -> Self {
        Self {
            move_speed: 5.0,
            jump_speed: 7.0,
            gravity: 20.0,
            vertical_velocity: 0.0,
            grounded: false,
            spawn_point: Vec3::ZERO,
            initialized: false,
            player: -1,
        }
    }
}

impl PlayerController {
    /// Who this robot answers to: its own player, or with two at the couch, the first robot
    /// player 0; alone, every device together.
    fn who(&self, ctx: &Context<'_>) -> Option<u32> {
        match u32::try_from(self.player) {
            Ok(player) => Some(player),
            Err(_) => (ctx.player_count() >= 2).then_some(0),
        }
    }

    fn axis(&self, ctx: &Context<'_>, name: &str) -> f32 {
        match self.who(ctx) {
            Some(player) => ctx.player_axis(player, name),
            None => ctx.axis(name),
        }
    }

    fn pressed(&self, ctx: &Context<'_>, name: &str) -> bool {
        match self.who(ctx) {
            Some(player) => ctx.player_action_pressed(player, name),
            None => ctx.action_pressed(name),
        }
    }
}

impl Behaviour for PlayerController {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if !self.initialized {
            self.spawn_point = ctx.transform().translation;
            self.initialized = true;
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        // Movement is relative to the camera's orbit angle (published by CameraFollow).
        let yaw = ctx.global("camera_yaw") as f32;
        let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        let mut direction =
            forward * self.axis(ctx, "MoveForward") + right * self.axis(ctx, "MoveRight");
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }

        self.vertical_velocity -= self.gravity * dt;
        if self.grounded && self.pressed(ctx, "Jump") {
            self.vertical_velocity = self.jump_speed;
            ctx.play_sound("sounds/jump.wav", 0.6);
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

        // Animation: wave after winning, walk while moving on the ground, otherwise idle.
        let me = ctx.entity();
        if ctx.global("won") > 0.5 {
            ctx.play_animation(me, "Wave", 0.3, true);
        } else if self.grounded && direction.length() > 0.1 {
            ctx.play_animation(me, "Walk", 0.15, true);
        } else {
            ctx.play_animation(me, "Idle", 0.25, true);
        }

        if ctx.transform().translation.y < -10.0 {
            let respawn = Transform {
                translation: self.spawn_point,
                ..ctx.transform()
            };
            ctx.set_transform(&respawn);
            self.vertical_velocity = 0.0;
            let falls = ctx.global("falls") + 1.0;
            ctx.set_global("falls", falls);
        }
    }
}

/// Orbits the player at a distance and height, smoothing its movement.
#[derive(Component, Debug)]
pub struct CameraFollow {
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

impl Default for CameraFollow {
    fn default() -> Self {
        Self {
            distance: 8.0,
            height: 4.0,
            orbit_degrees_per_second: 90.0,
            smoothing: 6.0,
            yaw: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for CameraFollow {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(player) = ctx.find_entity("Player") else {
            return;
        };
        let Some(target) = ctx.transform_of(player) else {
            return;
        };
        self.yaw += ctx.axis("CameraOrbit") * self.orbit_degrees_per_second.to_radians() * dt;

        let focus = target.translation + Vec3::new(0.0, 1.0, 0.0);
        let desired = target.translation
            + Vec3::new(
                self.yaw.sin() * self.distance,
                self.height,
                self.yaw.cos() * self.distance,
            );
        let current = ctx.transform().translation;
        let position = if self.initialized {
            current + (desired - current) * (self.smoothing * dt).min(1.0)
        } else {
            self.initialized = true;
            desired
        };
        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(focus, Vec3::Y);
        ctx.set_transform(&camera);
        ctx.set_global("camera_yaw", f64::from(self.yaw));
    }
}

/// Spins and bobs; adds to the score and disappears when the player touches it.
#[derive(Component, Debug)]
pub struct Pickup {
    #[property]
    value: f32,
    #[property]
    spin_degrees_per_second: f32,
    #[property]
    bob_height: f32,
    #[property]
    bob_speed: f32,
    #[property]
    base_height: f32,
    #[property]
    age: f32,
    #[property]
    initialized: bool,
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            value: 1.0,
            spin_degrees_per_second: 120.0,
            bob_height: 0.2,
            bob_speed: 3.0,
            base_height: 0.0,
            age: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for Pickup {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.initialized {
            self.base_height = ctx.transform().translation.y;
            self.initialized = true;
        }
        self.age += dt;
        {
            let mut transform = ctx.transform_mut();
            transform.rotation =
                Quat::from_rotation_y((self.spin_degrees_per_second * self.age).to_radians());
            transform.translation.y =
                self.base_height + self.bob_height * (self.age * self.bob_speed).sin();
        }

        let touched_by_player = ctx
            .overlaps()
            .into_iter()
            .any(|e| ctx.entity_name(e).as_deref() == Some("Player"));
        if touched_by_player {
            let score = ctx.global("score") + f64::from(self.value);
            ctx.set_global("score", score);
            ctx.play_sound("sounds/pickup.wav", 0.8);
            // A short, light buzz on a pad; nothing on a keyboard, in a replay or headless.
            ctx.rumble(Pad::PLAYER, 0.25, 0.6, 0.12);
            let at = ctx.transform().translation;
            let sparkle = Transform {
                translation: at,
                ..Transform::default()
            };
            ctx.spawn_prefab("prefabs/sparkle.ron", &sparkle);
            let me = ctx.entity();
            ctx.despawn(me);
        }
    }
}

/// Shows the score, detects the win, and handles quick save / quick load.
#[derive(Component, Debug)]
pub struct ScoreManager {
    #[property]
    total: f32,
    #[property]
    shown_score: f32,
    #[property]
    won: bool,
    /// A second robot is in, for a second local player (Phase 60).
    #[property]
    second_player: bool,
}

impl Default for ScoreManager {
    fn default() -> Self {
        Self {
            total: 6.0,
            shown_score: -1.0,
            won: false,
            second_player: false,
        }
    }
}

impl Behaviour for ScoreManager {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        // The opening: the sun dims and comes back (Phase 42).
        ctx.play_sequence("cutscenes/opening.sequence.ron");
        // Couch play (Phase 60): pads join with South or Start. The first robot keeps reading
        // every device; a second player gets a robot of their own.
        ctx.set_players_joining(true);
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if !self.second_player && ctx.player_count() >= 2 {
            self.second_player = true;
            let at = Transform {
                translation: Vec3::new(2.0, 1.0, 8.0),
                ..Transform::default()
            };
            ctx.spawn_prefab("prefabs/robot_two.ron", &at);
            ctx.info("A second player joined");
        }
        let score = ctx.global("score") as f32;
        if score >= self.total && !self.won {
            self.won = true;
            ctx.set_global("won", 1.0);
            ctx.play_sound("sounds/win.wav", 1.0);
            ctx.info(format_args!("All {} pickups collected!", self.total));
        }
        if score != self.shown_score {
            self.shown_score = score;
            let status = if self.won {
                format!("You collected all {}!  (F9: load quicksave)", self.total)
            } else {
                format!("Score: {score} / {}   (F5 save, F9 load)", self.total)
            };
            ctx.set_status(&status);
        }

        // Heads-up display.
        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 370.0, 64.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        let counter = format!("PICKUPS {} / {}", score as i32, self.total as i32);
        ctx.ui_text(
            Vec2::new(40.0, 32.0),
            40.0,
            &counter,
            Color::rgb(1.0, 0.85, 0.3),
            Align::Left,
        );
        if self.won {
            ctx.ui_text(
                Vec2::new(screen.x * 0.5, 120.0),
                80.0,
                "YOU WIN!",
                Color::WHITE,
                Align::Center,
            );
        }
        ctx.ui_text(
            Vec2::new(screen.x - 24.0, screen.y - 44.0),
            22.0,
            controls_hint(ctx),
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Right,
        );

        if ctx.action_pressed("Save") {
            ctx.save_game("quicksave");
        }
        if ctx.action_pressed("Load") {
            ctx.load_game("quicksave");
        }
    }
}

/// The controls, for whatever the player last touched: the keyboard, or a pad with its own
/// family's button names.
fn controls_hint(ctx: &Context<'_>) -> &'static str {
    match ctx.last_input_device() {
        InputDevice::KeyboardMouse => "WASD move   Space jump   Q/E camera   F5/F9 save/load",
        // The on-screen controls are a pad's, sticks and all, as in the C++ demo.
        InputDevice::Gamepad | InputDevice::Touch => match ctx.pad_family(Pad::PLAYER) {
            Some(PadFamily::PlayStation) => {
                "Left stick move   Cross jump   Right stick camera   Options/Share save/load"
            }
            Some(PadFamily::Nintendo) => {
                "Left stick move   B jump   Right stick camera   +/- save/load"
            }
            _ => "Left stick move   A jump   Right stick camera   Menu/View save/load",
        },
    }
}

ackee::module!(
    "demo_rust",
    [PlayerController, CameraFollow, Pickup, ScoreManager]
);
