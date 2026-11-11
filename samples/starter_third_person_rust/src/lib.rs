//! The third-person action template (Phase 91a), in Rust: a courtyard seen over the shoulder.
//!
//! `ackee new my_game --template third_person --lang rust` copies this project, with the starter
//! pack and the courtyard in `assets/`; `samples/starter_third_person_cpp` and
//! `samples/starter_third_person_graph` are the same game in C++ and as graphs, and the three play
//! a replay to the same numbers.
//!
//! - [`Courtyard`] keeps the round (gems found, foes beaten) and draws the heads-up display.
//! - [`Enemy`] chases the hero it can see and bites it; its health is an attribute.
//! - [`Gem`] spins, bobs and is collected.
//! - [`Hero`] runs, turns, jumps, dodges (paid for in stamina, an attribute an effect takes
//!   from and another refills) and swings a sword at what is in front of it.
//!
//! The camera is the engine's: a `Follow` rig in the level (Phase 87c). The components update in
//! the order `module!` lists them, alphabetical, as the graph version's do.

use ackee::prelude::*;

const HEALTH: &str = "health";
const STAMINA: &str = "stamina";

fn add_global(ctx: &mut Context<'_>, name: &str, amount: f64) {
    let value = ctx.global(name) + amount;
    ctx.set_global(name, value);
}

/// The round, and the heads-up display.
#[derive(Component, Debug)]
pub struct Courtyard {
    #[property]
    gems_total: i32,
    #[property]
    foes_total: i32,
    #[property]
    cleared: bool,
}

impl Default for Courtyard {
    fn default() -> Self {
        Self {
            gems_total: 6,
            foes_total: 3,
            cleared: false,
        }
    }
}

impl Behaviour for Courtyard {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let gems = ctx.global("gems") as i32;
        let kills = ctx.global("kills") as i32;
        if !self.cleared && gems >= self.gems_total && kills >= self.foes_total {
            self.cleared = true;
            ctx.set_global("cleared", 1.0);
            ctx.play_sound("sounds/horn.wav", 0.8);
        }

        // The heads-up display: the hero's health and stamina, what is left to do.
        let (health, stamina) = match ctx.find_entity("Hero") {
            Some(hero) => (
                ctx.attribute(hero, HEALTH).unwrap_or(0.0),
                ctx.attribute(hero, STAMINA).unwrap_or(0.0),
            ),
            None => (0.0, 0.0),
        };
        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 320.0, 76.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.ui_rect(
            Rect::new(36.0, 34.0, 288.0, 18.0),
            Color::rgba(0.25, 0.05, 0.05, 0.9),
        );
        ctx.ui_rect(
            Rect::new(36.0, 34.0, 288.0 * health / 100.0, 18.0),
            Color::rgb(0.85, 0.15, 0.12),
        );
        ctx.ui_rect(
            Rect::new(36.0, 62.0, 288.0, 12.0),
            Color::rgba(0.15, 0.15, 0.05, 0.9),
        );
        ctx.ui_rect(
            Rect::new(36.0, 62.0, 288.0 * stamina / 100.0, 12.0),
            Color::rgb(0.85, 0.75, 0.2),
        );
        let text = format!("GEMS {gems} / {}", self.gems_total);
        ctx.ui_text(
            Vec2::new(screen.x - 36.0, 24.0),
            34.0,
            &text,
            Color::rgb(0.4, 1.0, 0.6),
            Align::Right,
        );
        let text = format!("FOES {kills} / {}", self.foes_total);
        ctx.ui_text(
            Vec2::new(screen.x - 36.0, 64.0),
            28.0,
            &text,
            Color::WHITE,
            Align::Right,
        );
        if self.cleared {
            let cx = screen.x * 0.5;
            ctx.ui_rect(
                Rect::new(cx - 300.0, 150.0, 600.0, 110.0),
                Color::rgba(0.0, 0.0, 0.0, 0.6),
            );
            ctx.ui_text(
                Vec2::new(cx, 164.0),
                64.0,
                "COURTYARD CLEAR",
                Color::WHITE,
                Align::Center,
            );
        }
        ctx.ui_text(
            Vec2::new(24.0, screen.y - 44.0),
            22.0,
            "WASD run   mouse or arrows turn   click or J swing   Shift dodge   Space jump",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Left,
        );
    }
}

/// Chases the hero when it is near enough to see, and bites it when it is in reach.
#[derive(Component, Debug)]
pub struct Enemy {
    /// Metres a second.
    #[property]
    speed: f32,
    /// How far away it notices the hero, metres.
    #[property]
    sight: f32,
    /// How close it must be to bite, metres.
    #[property]
    reach: f32,
    /// Seconds between bites.
    #[property]
    bite_interval: f32,
    #[property]
    cooldown: f32,
}

impl Default for Enemy {
    fn default() -> Self {
        Self {
            speed: 2.6,
            sight: 14.0,
            reach: 1.5,
            bite_interval: 1.2,
            cooldown: 0.0,
        }
    }
}

impl Behaviour for Enemy {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        if ctx.attribute(me, HEALTH).unwrap_or(0.0) <= 0.0 {
            add_global(ctx, "kills", 1.0);
            ctx.play_sound("sounds/enemy_die.wav", 0.8);
            let at = ctx.transform().translation;
            ctx.spawn_prefab("effects/burst.ron", &Transform::from_xyz(at.x, at.y, at.z));
            ctx.despawn(me);
            return;
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
        let Some(hero) = ctx.find_entity("Hero") else {
            return;
        };
        let target = ctx.transform_of(hero).map_or(Vec3::ZERO, |t| t.translation);
        let at = ctx.transform().translation;
        let dx = target.x - at.x;
        let dz = target.z - at.z;
        let distance = (dx * dx + dz * dz).sqrt();
        let chasing = distance < self.sight && distance > self.reach;
        let step = if chasing {
            self.speed * dt / distance
        } else {
            0.0
        };
        ctx.move_character(Vec3::new(dx * step, -2.0 * dt, dz * step), dt);
        if distance > 0.01 {
            ctx.transform_mut().rotation = Quat::from_rotation_y((-dx).atan2(-dz));
        }
        if distance <= self.reach && self.cooldown <= 0.0 {
            self.cooldown = self.bite_interval;
            ctx.apply_effect(hero, "third_person/bite.effect.ron", false);
            add_global(ctx, "bites", 1.0);
            ctx.play_sound("sounds/hurt.wav", 0.7);
            ctx.play_animation(me, "Attack", 0.1, false);
        } else if chasing {
            ctx.play_animation(me, "Run", 0.2, true);
        } else if self.cooldown <= 0.0 {
            ctx.play_animation(me, "Idle", 0.3, true);
        }
    }
}

/// Spins and bobs; the hero collects it by walking into it.
#[derive(Component, Debug)]
pub struct Gem {
    /// Radians a second.
    #[property]
    spin: f32,
    #[property]
    age: f32,
    #[property]
    base_height: f32,
    #[property]
    initialized: bool,
}

impl Default for Gem {
    fn default() -> Self {
        Self {
            spin: 2.0,
            age: 0.0,
            base_height: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for Gem {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.initialized {
            self.initialized = true;
            self.base_height = ctx.transform().translation.y;
        }
        self.age += dt;
        {
            let mut transform = ctx.transform_mut();
            transform.rotation = Quat::from_rotation_y(self.age * self.spin);
            transform.translation.y = self.base_height + 0.15 * (self.age * 3.0).sin();
        }
        let touched = ctx
            .overlaps()
            .into_iter()
            .any(|e| ctx.entity_name(e).as_deref() == Some("Hero"));
        if touched {
            add_global(ctx, "gems", 1.0);
            ctx.play_sound("sounds/pickup.wav", 0.8);
            let at = ctx.transform().translation;
            ctx.spawn_prefab(
                "effects/sparkle.ron",
                &Transform::from_xyz(at.x, at.y, at.z),
            );
            let me = ctx.entity();
            ctx.despawn(me);
        }
    }
}

/// Runs where it faces, turns with the mouse, jumps, dodges and swings a sword.
#[derive(Component, Debug)]
pub struct Hero {
    /// Metres a second.
    #[property]
    move_speed: f32,
    /// Metres a second during a dodge.
    #[property]
    dodge_speed: f32,
    #[property]
    dodge_seconds: f32,
    /// Stamina a dodge needs (the effect `third_person/dodge_cost.effect.ron` takes it).
    #[property]
    dodge_stamina: f32,
    #[property]
    jump_speed: f32,
    #[property]
    gravity: f32,
    /// Radians a second the arrow keys and the stick turn.
    #[property]
    turn_speed: f32,
    #[property]
    mouse_sensitivity: f32,
    /// Seconds between swings.
    #[property]
    attack_interval: f32,
    #[property]
    yaw: f32,
    #[property]
    vertical_velocity: f32,
    #[property]
    grounded: bool,
    /// Seconds of the dodge left.
    #[property]
    dodging: f32,
    /// Seconds until the next swing.
    #[property]
    attack_cooldown: f32,
    #[property]
    spawn_point: Vec3,
    #[property]
    initialized: bool,
}

impl Default for Hero {
    fn default() -> Self {
        Self {
            move_speed: 5.0,
            dodge_speed: 13.0,
            dodge_seconds: 0.25,
            dodge_stamina: 30.0,
            jump_speed: 6.0,
            gravity: 18.0,
            turn_speed: 2.5,
            mouse_sensitivity: 0.0025,
            attack_interval: 0.45,
            yaw: 0.0,
            vertical_velocity: 0.0,
            grounded: false,
            dodging: 0.0,
            attack_cooldown: 0.0,
            spawn_point: Vec3::ZERO,
            initialized: false,
        }
    }
}

impl Behaviour for Hero {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        if !self.initialized {
            self.initialized = true;
            self.spawn_point = ctx.transform().translation;
            ctx.capture_mouse(true);
            ctx.apply_effect(me, "third_person/stamina_regen.effect.ron", false);
        }

        // Turn: the keys and the stick at a speed, the mouse by how far it moved. The camera
        // rig follows behind.
        let mouse = ctx.mouse_delta();
        self.yaw =
            self.yaw - ctx.axis("Turn") * self.turn_speed * dt - mouse.x * self.mouse_sensitivity;
        ctx.transform_mut().rotation = Quat::from_rotation_y(self.yaw);

        // Run where it faces; a dodge is a burst straight ahead, paid for in stamina.
        let sin = self.yaw.sin();
        let cos = self.yaw.cos();
        let stamina = ctx.attribute(me, STAMINA).unwrap_or(0.0);
        if ctx.action_pressed("Dodge") && self.dodging <= 0.0 && stamina >= self.dodge_stamina {
            ctx.apply_effect(me, "third_person/dodge_cost.effect.ron", false);
            self.dodging = self.dodge_seconds;
            add_global(ctx, "dodges", 1.0);
            ctx.play_sound("sounds/swing.wav", 0.5);
        }
        let (mut x, mut z, speed) = if self.dodging > 0.0 {
            self.dodging -= dt;
            (-sin, -cos, self.dodge_speed)
        } else {
            let forward = ctx.axis("MoveForward");
            let right = ctx.axis("MoveRight");
            (
                -sin * forward + cos * right,
                -cos * forward - sin * right,
                self.move_speed,
            )
        };
        let length = (x * x + z * z).sqrt();
        if length > 1.0 {
            x /= length;
            z /= length;
        }
        self.vertical_velocity -= self.gravity * dt;
        if self.grounded && ctx.action_pressed("Jump") {
            self.vertical_velocity = self.jump_speed;
            ctx.play_sound("sounds/jump.wav", 0.5);
        }
        let stride = speed * dt;
        let desired = Vec3::new(x * stride, self.vertical_velocity * dt, z * stride);
        self.grounded = ctx.move_character(desired, dt).is_some_and(|m| m.grounded);
        if self.grounded && self.vertical_velocity < 0.0 {
            self.vertical_velocity = -1.0;
        }

        // The sword: everything tagged Enemy in a sphere in front takes the cut.
        self.attack_cooldown = (self.attack_cooldown - dt).max(0.0);
        if ctx.action_pressed("Attack") && self.attack_cooldown <= 0.0 {
            self.attack_cooldown = self.attack_interval;
            add_global(ctx, "swings", 1.0);
            ctx.play_sound("sounds/swing.wav", 0.7);
            ctx.play_animation(me, "Attack", 0.08, false);
            let at = ctx.transform().translation;
            let centre = Vec3::new(at.x - sin * 1.1, at.y, at.z - cos * 1.1);
            for other in ctx.overlap_sphere(centre, 1.1, LayerMask::ALL) {
                if ctx.has_tag(other, "Enemy") {
                    ctx.apply_effect(other, "third_person/slash.effect.ron", false);
                    add_global(ctx, "hits", 1.0);
                    ctx.play_sound("sounds/hit.wav", 0.7);
                }
            }
        } else if self.attack_cooldown < self.attack_interval - 0.35 {
            let moving = length > 0.1;
            ctx.play_animation(me, if moving { "Run" } else { "Idle" }, 0.2, true);
        }

        // Out of health, or off the edge of the world: back to the start, healed.
        let fallen = ctx.transform().translation.y < -10.0;
        if fallen || ctx.attribute(me, HEALTH).unwrap_or(0.0) <= 0.0 {
            let mut back = ctx.transform();
            back.translation = self.spawn_point;
            ctx.set_transform(&back);
            self.vertical_velocity = 0.0;
            ctx.set_attribute_base(me, HEALTH, 100.0);
            add_global(ctx, "deaths", 1.0);
        }
    }
}

ackee::module!("starter_third_person_rust", [Courtyard, Enemy, Gem, Hero]);
