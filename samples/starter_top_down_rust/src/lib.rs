//! The top-down template (Phase 91a), in Rust: an arena seen from above.
//!
//! `ackee new my_game --template top_down --lang rust` copies this project, with the starter pack
//! and the arena in `assets/`; `samples/starter_top_down_cpp` and `samples/starter_top_down_graph`
//! are the same game in C++ and as graphs, and the three play a replay to the same numbers.
//!
//! - [`Arena`] sends the waves in from the gates and draws the heads-up display.
//! - [`Bolt`] flies the way the ranger aimed, and hurts the first enemy it touches.
//! - [`Drone`] homes in on the ranger and hurts it by touch.
//! - [`Ranger`] moves with one hand and aims and fires with the other.
//!
//! The camera is the engine's: an `Orbit` rig that does not turn (Phase 87c). The components
//! update in the order `module!` lists them, alphabetical, as the graph version's do.

use ackee::prelude::*;

const HEALTH: &str = "health";

fn add_global(ctx: &mut Context<'_>, name: &str, amount: f64) {
    let value = ctx.global(name) + amount;
    ctx.set_global(name, value);
}

/// Where the drones come in: the four gates, in the order the waves use them.
const GATES: [Vec3; 4] = [
    Vec3::new(0.0, 0.9, -13.5),
    Vec3::new(13.5, 0.9, 0.0),
    Vec3::new(0.0, 0.9, 13.5),
    Vec3::new(-13.5, 0.9, 0.0),
];

/// The waves, and the heads-up display.
#[derive(Component, Debug)]
pub struct Arena {
    /// Seconds between one drone and the next in a wave.
    #[property]
    spawn_interval: f32,
    /// Seconds between the last drone of a wave going and the next wave.
    #[property]
    rest_seconds: f32,
    #[property]
    wave: i32,
    /// Drones of this wave still to come in.
    #[property]
    to_spawn: i32,
    #[property]
    spawn_timer: f32,
    /// Seconds until the next wave, once the arena is empty.
    #[property]
    rest: f32,
    /// The gate the last drone came in at.
    #[property]
    gate: i32,
    #[property]
    over: bool,
}

impl Default for Arena {
    fn default() -> Self {
        Self {
            spawn_interval: 0.8,
            rest_seconds: 2.5,
            wave: 0,
            to_spawn: 0,
            spawn_timer: 0.0,
            rest: 1.0,
            gate: 0,
            over: false,
        }
    }
}

impl Behaviour for Arena {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let ranger = ctx.find_entity("Ranger");
        let health = ranger.map_or(0.0, |r| ctx.attribute(r, HEALTH).unwrap_or(0.0));
        if !self.over {
            if health <= 0.0 {
                self.over = true;
                ctx.set_global("game_over", 1.0);
                ctx.play_sound("sounds/horn.wav", 0.8);
            } else if self.to_spawn > 0 {
                // A wave coming in: a drone at the next gate every `spawn_interval`.
                self.spawn_timer -= dt;
                if self.spawn_timer <= 0.0 {
                    self.spawn_timer = self.spawn_interval;
                    self.to_spawn -= 1;
                    self.gate = (self.gate + 1) % 4;
                    let at = GATES[self.gate as usize];
                    ctx.spawn_prefab("top_down/drone.ron", &Transform::from_xyz(at.x, at.y, at.z));
                    add_global(ctx, "alive", 1.0);
                }
            } else if ctx.global("alive") <= 0.0 {
                // The arena is empty: a breather, then a bigger wave.
                self.rest -= dt;
                if self.rest <= 0.0 {
                    self.rest = self.rest_seconds;
                    self.wave += 1;
                    self.to_spawn = 2 + self.wave * 2;
                    self.spawn_timer = 0.0;
                    ctx.set_global("wave", f64::from(self.wave));
                    ctx.play_sound("sounds/horn.wav", 0.5);
                }
            }
        } else if ctx.action_pressed("Restart") {
            ctx.reload_scene();
        }

        // The heads-up display.
        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 320.0, 56.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.ui_rect(
            Rect::new(36.0, 38.0, 288.0, 20.0),
            Color::rgba(0.25, 0.05, 0.05, 0.9),
        );
        ctx.ui_rect(
            Rect::new(36.0, 38.0, 288.0 * health / 100.0, 20.0),
            Color::rgb(0.85, 0.15, 0.12),
        );
        let text = format!("WAVE {}", self.wave);
        ctx.ui_text(
            Vec2::new(screen.x * 0.5, 24.0),
            40.0,
            &text,
            Color::WHITE,
            Align::Center,
        );
        let score = ctx.global("score") as i32;
        let text = format!("SCORE {score}");
        ctx.ui_text(
            Vec2::new(screen.x - 36.0, 24.0),
            34.0,
            &text,
            Color::rgb(1.0, 0.85, 0.3),
            Align::Right,
        );
        if self.over {
            let cx = screen.x * 0.5;
            ctx.ui_rect(
                Rect::new(cx - 260.0, 200.0, 520.0, 150.0),
                Color::rgba(0.0, 0.0, 0.0, 0.6),
            );
            ctx.ui_text(
                Vec2::new(cx, 214.0),
                64.0,
                "OVERRUN",
                Color::WHITE,
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(cx, 296.0),
                28.0,
                "press R to try again",
                Color::rgba(1.0, 1.0, 1.0, 0.8),
                Align::Center,
            );
        }
        ctx.ui_text(
            Vec2::new(24.0, screen.y - 44.0),
            22.0,
            "WASD move   arrows aim and fire   click or Space fire ahead",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Left,
        );
    }
}

/// Flies the way the ranger aimed, hurts the first enemy it touches, and stops at anything
/// solid or when its life runs out.
#[derive(Component, Debug)]
pub struct Bolt {
    /// Metres a second.
    #[property]
    speed: f32,
    /// Seconds it flies before it fizzles out.
    #[property]
    life: f32,
    #[property]
    dir_x: f32,
    #[property]
    dir_z: f32,
    #[property]
    started: bool,
}

impl Default for Bolt {
    fn default() -> Self {
        Self {
            speed: 18.0,
            life: 1.2,
            dir_x: 0.0,
            dir_z: 0.0,
            started: false,
        }
    }
}

impl Behaviour for Bolt {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            // Which way to fly: where the ranger aims (it publishes its aim every frame).
            self.started = true;
            self.dir_x = ctx.global("aim_x") as f32;
            self.dir_z = ctx.global("aim_z") as f32;
        }
        self.life -= dt;
        let at = ctx.transform().translation;
        let step = self.speed * dt;
        ctx.transform_mut().translation =
            Vec3::new(at.x + self.dir_x * step, at.y, at.z + self.dir_z * step);
        let mut hit = false;
        for other in ctx.overlaps() {
            if ctx.has_tag(other, "Enemy") && !hit {
                ctx.apply_effect(other, "top_down/bolt.effect.ron", false);
                add_global(ctx, "hits", 1.0);
                hit = true;
            } else if ctx.has_tag(other, "Solid") {
                hit = true;
            }
        }
        let me = ctx.entity();
        if hit {
            let here = ctx.transform().translation;
            ctx.spawn_prefab(
                "effects/sparks.ron",
                &Transform::from_xyz(here.x, here.y, here.z),
            );
            ctx.despawn(me);
        } else if self.life <= 0.0 {
            ctx.despawn(me);
        }
    }
}

/// Homes in on the ranger and hurts it by touch.
#[derive(Component, Debug)]
pub struct Drone {
    /// Metres a second.
    #[property]
    speed: f32,
    /// Seconds between touches.
    #[property]
    touch_interval: f32,
    #[property]
    points: i32,
    #[property]
    cooldown: f32,
}

impl Default for Drone {
    fn default() -> Self {
        Self {
            speed: 3.0,
            touch_interval: 0.8,
            points: 10,
            cooldown: 0.0,
        }
    }
}

impl Behaviour for Drone {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        if ctx.attribute(me, HEALTH).unwrap_or(0.0) <= 0.0 {
            add_global(ctx, "kills", 1.0);
            add_global(ctx, "score", f64::from(self.points));
            add_global(ctx, "alive", -1.0);
            ctx.play_sound("sounds/enemy_die.wav", 0.7);
            let at = ctx.transform().translation;
            ctx.spawn_prefab("effects/burst.ron", &Transform::from_xyz(at.x, at.y, at.z));
            ctx.despawn(me);
            return;
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
        let Some(ranger) = ctx.find_entity("Ranger") else {
            return;
        };
        let target = ctx
            .transform_of(ranger)
            .map_or(Vec3::ZERO, |t| t.translation);
        let at = ctx.transform().translation;
        let dx = target.x - at.x;
        let dz = target.z - at.z;
        let distance = (dx * dx + dz * dz).sqrt();
        let step = if distance > 0.9 {
            self.speed * dt / distance
        } else {
            0.0
        };
        ctx.move_character(Vec3::new(dx * step, -2.0 * dt, dz * step), dt);
        if distance > 0.01 {
            ctx.transform_mut().rotation = Quat::from_rotation_y((-dx).atan2(-dz));
        }
        if distance <= 1.1 && self.cooldown <= 0.0 && ctx.global("game_over") < 0.5 {
            self.cooldown = self.touch_interval;
            ctx.apply_effect(ranger, "top_down/touch.effect.ron", false);
            add_global(ctx, "hurts", 1.0);
            ctx.play_sound("sounds/hurt.wav", 0.7);
        }
    }
}

/// Moves with WASD or the left stick; aims with the arrow keys or the right stick and fires
/// while aiming, or fires the way it faces with the button.
#[derive(Component, Debug)]
pub struct Ranger {
    /// Metres a second.
    #[property]
    move_speed: f32,
    /// Seconds between bolts.
    #[property]
    fire_interval: f32,
    /// Which way it aims: a unit vector on the ground.
    #[property]
    aim_x: f32,
    #[property]
    aim_z: f32,
    #[property]
    cooldown: f32,
}

impl Default for Ranger {
    fn default() -> Self {
        Self {
            move_speed: 6.0,
            fire_interval: 0.18,
            aim_x: 0.0,
            aim_z: -1.0,
            cooldown: 0.0,
        }
    }
}

impl Behaviour for Ranger {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.global("game_over") > 0.5 {
            return;
        }
        // Move on the ground, at most at full speed on a diagonal.
        let mut x = ctx.axis("MoveRight");
        let mut z = -ctx.axis("MoveForward");
        let length = (x * x + z * z).sqrt();
        if length > 1.0 {
            x /= length;
            z /= length;
        }
        let stride = self.move_speed * dt;
        ctx.move_character(Vec3::new(x * stride, -2.0 * dt, z * stride), dt);
        let me = ctx.entity();
        ctx.play_animation(me, if length > 0.1 { "Run" } else { "Idle" }, 0.2, true);

        // Aim where the right hand points; with nothing there, where it walks.
        let ax = ctx.axis("AimRight");
        let az = -ctx.axis("AimForward");
        let aim = (ax * ax + az * az).sqrt();
        if aim > 0.3 {
            self.aim_x = ax / aim;
            self.aim_z = az / aim;
        } else if length > 0.1 {
            self.aim_x = x / length;
            self.aim_z = z / length;
        }
        ctx.transform_mut().rotation = Quat::from_rotation_y((-self.aim_x).atan2(-self.aim_z));
        ctx.set_global("aim_x", f64::from(self.aim_x));
        ctx.set_global("aim_z", f64::from(self.aim_z));

        // Fire while aiming, or while the button is held.
        self.cooldown = (self.cooldown - dt).max(0.0);
        if (aim > 0.3 || ctx.action_down("Fire")) && self.cooldown <= 0.0 {
            self.cooldown = self.fire_interval;
            let at = ctx.transform().translation;
            let muzzle = Vec3::new(at.x + self.aim_x * 0.8, at.y + 0.2, at.z + self.aim_z * 0.8);
            ctx.spawn_prefab(
                "top_down/bolt.ron",
                &Transform::from_xyz(muzzle.x, muzzle.y, muzzle.z),
            );
            add_global(ctx, "shots", 1.0);
            ctx.play_sound("sounds/shoot.wav", 0.5);
        }
    }
}

ackee::module!("starter_top_down_rust", [Arena, Bolt, Drone, Ranger]);
