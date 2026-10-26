//! Ackee Blaster, the 2D sample, with gameplay written in Rust. `samples/blaster_cpp`
//! implements the same components in C++20; both play the shared scene in
//! `samples/blaster_assets` identically.
//!
//! Controls: arrows or WASD to fly, Space to fire, R to restart after game over.

use ackee::prelude::*;

/// How far the ship may fly from the center.
const SHIP_HALF_WIDTH: f32 = 15.0;
const SHIP_BOTTOM: f32 = -8.0;
const SHIP_TOP: f32 = 6.0;

fn named(ctx: &Context<'_>, entity: Entity, name: &str) -> bool {
    ctx.entity_name(entity).as_deref() == Some(name)
}

/// The player's ship: flies, fires lasers, and loses a life when an asteroid hits it.
#[derive(Component, Debug)]
pub struct Ship {
    #[property]
    speed: f32,
    #[property]
    fire_interval: f32,
    #[property]
    cooldown: f32,
    #[property]
    invulnerable: f32,
}

impl Default for Ship {
    fn default() -> Self {
        Self {
            speed: 10.0,
            fire_interval: 0.18,
            cooldown: 0.0,
            invulnerable: 0.0,
        }
    }
}

impl Behaviour for Ship {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.global("game_over") > 0.5 {
            return;
        }
        let me = ctx.entity();
        let input = Vec3::new(ctx.axis("MoveRight"), ctx.axis("MoveUp"), 0.0);
        let mut transform = ctx.transform();
        let mut position = transform.translation + input * (self.speed * dt);
        position.x = position.x.clamp(-SHIP_HALF_WIDTH, SHIP_HALF_WIDTH);
        position.y = position.y.clamp(SHIP_BOTTOM, SHIP_TOP);
        transform.translation = position;
        ctx.set_transform(&transform);

        if let Some(exhaust) = ctx.find_entity("Exhaust") {
            let flame = Transform::from_xyz(position.x, position.y - 0.8, 0.0);
            ctx.set_transform_of(exhaust, &flame);
        }
        if input.y > 0.1 {
            ctx.play_sprite(me, "Thrust");
        } else {
            ctx.set_sprite_frame(me, 0);
        }

        self.cooldown = (self.cooldown - dt).max(0.0);
        if ctx.action_down("Fire") && self.cooldown <= 0.0 {
            self.cooldown = self.fire_interval;
            let muzzle = Transform::from_xyz(position.x, position.y + 0.9, 0.0);
            ctx.spawn_prefab("prefabs/laser.ron", &muzzle);
            ctx.play_sound("sounds/laser.wav", 0.35);
        }

        if self.invulnerable > 0.0 {
            self.invulnerable = (self.invulnerable - dt).max(0.0);
            let blink = (self.invulnerable * 10.0) as i32 % 2 == 1;
            let alpha = if blink { 0.25 } else { 1.0 };
            ctx.set_sprite_color(me, Color::rgba(1.0, 1.0, 1.0, alpha));
            return;
        }
        for other in ctx.overlaps() {
            if !named(ctx, other, "Asteroid") {
                continue;
            }
            ctx.despawn(other);
            ctx.spawn_prefab(
                "prefabs/explosion.ron",
                &Transform::from_xyz(position.x, position.y, 0.0),
            );
            ctx.play_sound("sounds/hit.wav", 0.7);
            let lives = ctx.global("lives") - 1.0;
            ctx.set_global("lives", lives);
            if lives <= 0.0 {
                ctx.set_global("game_over", 1.0);
                ctx.set_transform(&Transform::from_xyz(0.0, -40.0, 0.0));
                if let Some(exhaust) = ctx.find_entity("Exhaust") {
                    ctx.set_particles_emitting(exhaust, false);
                }
            } else {
                self.invulnerable = 2.0;
            }
            break;
        }
    }
}

/// A falling rock. Its speed and drift come from where it spawned, so all randomness
/// stays in the Spawner, and so does which of the sprite sheet's three rocks it is (a look
/// only: the collider is the same).
#[derive(Component, Debug, Default)]
pub struct Asteroid {
    #[property]
    velocity: Vec3,
    #[property]
    initialized: bool,
}

impl Behaviour for Asteroid {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let mut transform = ctx.transform();
        if !self.initialized {
            let x = transform.translation.x.abs();
            let speed = 2.5 + 3.0 * (x * 0.37).fract();
            let drift = ((x * 1.7).fract() - 0.5) * 3.0;
            self.velocity = Vec3::new(drift, -speed, 0.0);
            let rock = ["Spin", "SpinB", "SpinC"][((x * 2.3).fract() * 3.0) as usize % 3];
            let me = ctx.entity();
            ctx.play_sprite(me, rock);
            self.initialized = true;
        }
        transform.translation += self.velocity * dt;
        ctx.set_transform(&transform);
        if transform.translation.y < -11.0 {
            let me = ctx.entity();
            ctx.despawn(me);
        }
    }
}

/// A laser bolt: flies up and destroys the first asteroid it touches.
#[derive(Component, Debug)]
pub struct Laser {
    #[property]
    speed: f32,
}

impl Default for Laser {
    fn default() -> Self {
        Self { speed: 18.0 }
    }
}

impl Behaviour for Laser {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let mut transform = ctx.transform();
        transform.translation.y += self.speed * dt;
        ctx.set_transform(&transform);
        if transform.translation.y > 10.0 {
            ctx.despawn(me);
            return;
        }
        for other in ctx.overlaps() {
            if !named(ctx, other, "Asteroid") {
                continue;
            }
            let at = ctx.transform_of(other).unwrap_or(transform).translation;
            ctx.despawn(other);
            ctx.despawn(me);
            ctx.spawn_prefab(
                "prefabs/explosion.ron",
                &Transform::from_xyz(at.x, at.y, 0.0),
            );
            ctx.play_sound("sounds/explode.wav", 0.6);
            let score = ctx.global("score") + 10.0;
            ctx.set_global("score", score);
            break;
        }
    }
}

/// Drops asteroids from the top of the screen, faster as time goes on.
#[derive(Component, Debug)]
pub struct Spawner {
    #[property]
    interval: f32,
    #[property]
    min_interval: f32,
    #[property]
    timer: f32,
    #[property]
    elapsed: f32,
}

impl Default for Spawner {
    fn default() -> Self {
        Self {
            interval: 1.1,
            min_interval: 0.35,
            timer: 0.6,
            elapsed: 0.0,
        }
    }
}

impl Behaviour for Spawner {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.global("game_over") > 0.5 {
            return;
        }
        self.elapsed += dt;
        self.timer -= dt;
        if self.timer <= 0.0 {
            let x = ctx.random_range(-14.0, 14.0);
            ctx.spawn_prefab("prefabs/asteroid.ron", &Transform::from_xyz(x, 10.5, 0.0));
            self.timer = (self.interval - self.elapsed * 0.02).max(self.min_interval);
        }
    }
}

/// Score, lives, the title and the game over screen.
#[derive(Component, Debug, Default)]
pub struct Hud {
    #[property]
    time: f32,
    #[property]
    started: bool,
}

impl Behaviour for Hud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            self.started = true;
            ctx.save_game("start");
            ctx.play_sound("sounds/start.wav", 0.5);
        }
        self.time += dt;
        let screen = ctx.ui_screen_size();
        let score = ctx.global("score") as i32;
        let lives = ctx.global("lives") as i32;

        let _scope = ctx.profile("hud");
        ctx.ui_text(
            Vec2::new(28.0, 20.0),
            36.0,
            &format!("SCORE {score:05}"),
            Color::WHITE,
            Align::Left,
        );
        for i in 0..lives {
            let x = screen.x - 28.0 - 44.0 * (i + 1) as f32;
            ctx.ui_image(
                Rect::new(x, 22.0, 36.0, 36.0),
                "textures/ship_icon.png",
                Color::WHITE,
            );
        }
        if self.time < 3.0 {
            let alpha = (3.0 - self.time).min(1.0);
            let center = screen.x * 0.5;
            ctx.ui_text(
                Vec2::new(center, 250.0),
                80.0,
                "ACKEE BLASTER",
                Color::rgba(1.0, 0.85, 0.3, alpha),
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(center, 350.0),
                26.0,
                "Arrows or WASD to fly, Space to fire",
                Color::rgba(0.8, 0.85, 1.0, alpha),
                Align::Center,
            );
        }
        if ctx.global("game_over") > 0.5 {
            ctx.ui_rect(
                Rect::new(0.0, 0.0, screen.x, screen.y),
                Color::rgba(0.0, 0.0, 0.0, 0.55),
            );
            let center = screen.x * 0.5;
            ctx.ui_text(
                Vec2::new(center, 250.0),
                96.0,
                "GAME OVER",
                Color::rgb(1.0, 0.35, 0.3),
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(center, 380.0),
                30.0,
                &format!("Final score {score}"),
                Color::WHITE,
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(center, 430.0),
                26.0,
                "Press R to play again",
                Color::rgb(0.8, 0.85, 1.0),
                Align::Center,
            );
            if ctx.action_pressed("Restart") {
                ctx.load_game("start");
            }
        }
    }
}

ackee::module!("blaster_rust", [Ship, Asteroid, Laser, Spawner, Hud]);
