//! The co-op survival template (Phase 91a), in Rust: a campfire to keep burning through the night.
//!
//! `ackee new my_game --template survival --lang rust` copies this project, with the starter pack
//! and the clearing in `assets/`; `samples/starter_survival_cpp` and
//! `samples/starter_survival_graph` are the same game in C++ and as graphs, and the three play a
//! replay to the same numbers.
//!
//! - [`Campfire`] burns its fuel (an attribute an effect takes from every second).
//! - [`Director`] runs the day and the night, sends the shades in at night, brings the second
//!   survivor in when a second player joins, and draws the heads-up display.
//! - [`Shade`] goes for the fire and drains it until it is driven off.
//! - [`Survivor`] is one player: it walks, chops wood, puts it on the fire and strikes shades.
//! - [`Tree`] falls when its wood is gone.
//!
//! Co-op is built in from the start: each survivor reads its own player's input and keeps its
//! own wood, and everything shared (the clock, the waves, the fire) is decided in one place,
//! which is what a host does for the players it has. The components update in the order
//! `module!` lists them, alphabetical, as the graph version's do.

use ackee::prelude::*;

const HEALTH: &str = "health";

fn add_global(ctx: &mut Context<'_>, name: &str, amount: f64) {
    let value = ctx.global(name) + amount;
    ctx.set_global(name, value);
}

/// Where the shades come out of the wood: six places on a ring round the fire, in turn.
const SPOTS: [Vec3; 6] = [
    Vec3::new(15.0, 0.95, 0.0),
    Vec3::new(7.5, 0.95, -13.0),
    Vec3::new(-7.5, 0.95, -13.0),
    Vec3::new(-15.0, 0.95, 0.0),
    Vec3::new(-7.5, 0.95, 13.0),
    Vec3::new(7.5, 0.95, 13.0),
];

/// Burns: its fuel runs down (the effect `survival/burn.effect.ron`), and when it is gone the
/// night has won.
#[derive(Component, Debug, Default)]
pub struct Campfire {
    #[property]
    lit: bool,
}

impl Behaviour for Campfire {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        if !self.lit {
            self.lit = true;
            ctx.apply_effect(me, "survival/burn.effect.ron", false);
        }
        let fuel = ctx.attribute(me, "fuel").unwrap_or(0.0);
        ctx.set_global("fuel", f64::from(fuel));
        if fuel <= 0.0 && ctx.global("fire_out") < 0.5 {
            ctx.set_global("fire_out", 1.0);
            ctx.play_sound("sounds/horn.wav", 0.8);
        }
    }
}

/// The day and the night, the shades, the second player, and the heads-up display.
#[derive(Component, Debug)]
pub struct Director {
    #[property]
    day_seconds: f32,
    #[property]
    night_seconds: f32,
    /// Nights to live through to win.
    #[property]
    nights_to_win: i32,
    /// Seconds between one shade and the next at night.
    #[property]
    spawn_interval: f32,
    /// Seconds into the day or the night.
    #[property]
    clock: f32,
    #[property]
    night: i32,
    #[property]
    is_night: bool,
    #[property]
    to_spawn: i32,
    #[property]
    spawn_timer: f32,
    /// The place the last shade came from.
    #[property]
    spot: i32,
    /// Whether the second survivor has come in.
    #[property]
    joined: bool,
    #[property]
    started: bool,
}

impl Default for Director {
    fn default() -> Self {
        Self {
            day_seconds: 10.0,
            night_seconds: 20.0,
            nights_to_win: 3,
            spawn_interval: 1.5,
            clock: 0.0,
            night: 0,
            is_night: false,
            to_spawn: 0,
            spawn_timer: 0.0,
            spot: 0,
            joined: false,
            started: false,
        }
    }
}

impl Behaviour for Director {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            self.started = true;
            ctx.set_players_joining(true);
        }
        // A second pad that joins brings the second survivor in, beside the fire.
        if !self.joined && ctx.player_count() >= 2 {
            self.joined = true;
            ctx.spawn_prefab(
                "survival/survivor_two.ron",
                &Transform::from_xyz(2.0, 0.95, 3.0),
            );
        }
        let over = ctx.global("fire_out") > 0.5 || ctx.global("won") > 0.5;
        if !over {
            self.clock += dt;
            if !self.is_night && self.clock >= self.day_seconds {
                // Dusk: the shades come.
                self.is_night = true;
                self.clock = 0.0;
                self.night += 1;
                self.to_spawn = 2 + self.night * 2;
                self.spawn_timer = 0.0;
                ctx.set_global("night", f64::from(self.night));
                ctx.set_global("is_night", 1.0);
                ctx.play_sound("sounds/horn.wav", 0.6);
            } else if self.is_night && self.clock >= self.night_seconds {
                // Dawn.
                self.is_night = false;
                self.clock = 0.0;
                ctx.set_global("is_night", 0.0);
                if self.night >= self.nights_to_win {
                    ctx.set_global("won", 1.0);
                    ctx.play_sound("sounds/horn.wav", 0.9);
                }
            }
            if self.is_night && self.to_spawn > 0 {
                self.spawn_timer -= dt;
                if self.spawn_timer <= 0.0 {
                    self.spawn_timer = self.spawn_interval;
                    self.to_spawn -= 1;
                    self.spot = (self.spot + 1) % 6;
                    let at = SPOTS[self.spot as usize];
                    ctx.spawn_prefab("survival/shade.ron", &Transform::from_xyz(at.x, at.y, at.z));
                }
            }
        }

        // The heads-up display. At night the screen is darker, but for the fire's glow.
        let screen = ctx.ui_screen_size();
        if self.is_night {
            ctx.ui_rect(
                Rect::new(0.0, 0.0, screen.x, screen.y),
                Color::rgba(0.02, 0.03, 0.1, 0.35),
            );
        }
        let fuel = ctx.global("fuel") as f32;
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 320.0, 84.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.ui_text(
            Vec2::new(36.0, 26.0),
            24.0,
            "FIRE",
            Color::rgb(1.0, 0.7, 0.3),
            Align::Left,
        );
        ctx.ui_rect(
            Rect::new(110.0, 32.0, 214.0, 16.0),
            Color::rgba(0.25, 0.1, 0.02, 0.9),
        );
        ctx.ui_rect(
            Rect::new(110.0, 32.0, 214.0 * fuel / 100.0, 16.0),
            Color::rgb(1.0, 0.55, 0.15),
        );
        let wood = format!(
            "WOOD {}   {}",
            ctx.global("wood_0") as i32,
            ctx.global("wood_1") as i32
        );
        ctx.ui_text(
            Vec2::new(36.0, 62.0),
            28.0,
            &wood,
            Color::WHITE,
            Align::Left,
        );
        let left = if self.is_night {
            self.night_seconds - self.clock
        } else {
            self.day_seconds - self.clock
        };
        let when = format!(
            "{} {}   {}",
            if self.is_night { "NIGHT" } else { "DAY" },
            if self.is_night {
                self.night
            } else {
                self.night + 1
            },
            left.ceil() as i32
        );
        ctx.ui_text(
            Vec2::new(screen.x - 36.0, 24.0),
            34.0,
            &when,
            Color::WHITE,
            Align::Right,
        );
        let cx = screen.x * 0.5;
        if ctx.global("won") > 0.5 {
            ctx.ui_rect(
                Rect::new(cx - 280.0, 200.0, 560.0, 110.0),
                Color::rgba(0.0, 0.0, 0.0, 0.6),
            );
            ctx.ui_text(
                Vec2::new(cx, 214.0),
                64.0,
                "DAWN. YOU LIVED.",
                Color::WHITE,
                Align::Center,
            );
        } else if ctx.global("fire_out") > 0.5 {
            ctx.ui_rect(
                Rect::new(cx - 280.0, 200.0, 560.0, 110.0),
                Color::rgba(0.0, 0.0, 0.0, 0.6),
            );
            ctx.ui_text(
                Vec2::new(cx, 214.0),
                64.0,
                "THE FIRE IS OUT",
                Color::WHITE,
                Align::Center,
            );
        }
        ctx.ui_text(
            Vec2::new(24.0, screen.y - 44.0),
            22.0,
            "WASD walk   E chop wood or feed the fire   Space strike   a second pad joins with Start",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Left,
        );
    }
}

/// Goes for the fire and drains its fuel until it is driven off.
#[derive(Component, Debug)]
pub struct Shade {
    /// Metres a second.
    #[property]
    speed: f32,
    /// Seconds between drains.
    #[property]
    drain_interval: f32,
    #[property]
    cooldown: f32,
}

impl Default for Shade {
    fn default() -> Self {
        Self {
            speed: 1.8,
            drain_interval: 1.0,
            cooldown: 0.0,
        }
    }
}

impl Behaviour for Shade {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        if ctx.attribute(me, HEALTH).unwrap_or(0.0) <= 0.0 {
            add_global(ctx, "kills", 1.0);
            ctx.play_sound("sounds/enemy_die.wav", 0.7);
            let at = ctx.transform().translation;
            ctx.spawn_prefab("effects/burst.ron", &Transform::from_xyz(at.x, at.y, at.z));
            ctx.despawn(me);
            return;
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
        let Some(fire) = ctx.find_entity("Campfire") else {
            return;
        };
        let target = ctx.transform_of(fire).map_or(Vec3::ZERO, |t| t.translation);
        let at = ctx.transform().translation;
        let dx = target.x - at.x;
        let dz = target.z - at.z;
        let distance = (dx * dx + dz * dz).sqrt();
        let step = if distance > 2.0 {
            self.speed * dt / distance
        } else {
            0.0
        };
        ctx.move_character(Vec3::new(dx * step, -2.0 * dt, dz * step), dt);
        ctx.play_animation(me, if step > 0.0 { "Run" } else { "Attack" }, 0.2, true);
        if distance > 0.01 {
            ctx.transform_mut().rotation = Quat::from_rotation_y((-dx).atan2(-dz));
        }
        if distance <= 2.2 && self.cooldown <= 0.0 && ctx.global("fire_out") < 0.5 {
            self.cooldown = self.drain_interval;
            ctx.apply_effect(fire, "survival/drain.effect.ron", false);
            add_global(ctx, "drains", 1.0);
        }
    }
}

/// One player: walks, chops wood, puts it on the fire, and strikes shades.
#[derive(Component, Debug)]
pub struct Survivor {
    /// The local player it answers to; -1 for whoever is playing alone (every device together).
    #[property]
    player: i32,
    /// Metres a second.
    #[property]
    move_speed: f32,
    /// Seconds between one chop, feed or strike and the next.
    #[property]
    action_interval: f32,
    /// Wood it can carry.
    #[property]
    wood_max: i32,
    #[property]
    wood: i32,
    /// Which way it faces: a unit vector on the ground.
    #[property]
    face_x: f32,
    #[property]
    face_z: f32,
    #[property]
    cooldown: f32,
}

impl Default for Survivor {
    fn default() -> Self {
        Self {
            player: -1,
            move_speed: 5.0,
            action_interval: 0.5,
            wood_max: 4,
            wood: 0,
            face_x: 0.0,
            face_z: -1.0,
            cooldown: 0.0,
        }
    }
}

impl Survivor {
    /// Who this survivor answers to: its own player; or, with two at the fire, the first
    /// survivor is player 0; alone, every device together.
    fn who(&self, ctx: &Context<'_>) -> i32 {
        if self.player >= 0 {
            self.player
        } else if ctx.player_count() >= 2 {
            0
        } else {
            -1
        }
    }

    fn axis(ctx: &Context<'_>, who: i32, name: &str) -> f32 {
        if who >= 0 {
            ctx.player_axis(who as u32, name)
        } else {
            ctx.axis(name)
        }
    }

    fn pressed(ctx: &Context<'_>, who: i32, name: &str) -> bool {
        if who >= 0 {
            ctx.player_action_pressed(who as u32, name)
        } else {
            ctx.action_pressed(name)
        }
    }
}

impl Behaviour for Survivor {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let who = self.who(ctx);
        let index = self.player.max(0);
        let over = ctx.global("fire_out") > 0.5 || ctx.global("won") > 0.5;

        // Walk on the ground, at most at full speed on a diagonal, facing the way it walks.
        let mut x = Self::axis(ctx, who, "MoveRight");
        let mut z = -Self::axis(ctx, who, "MoveForward");
        let length = (x * x + z * z).sqrt();
        if length > 1.0 {
            x /= length;
            z /= length;
        }
        let stride = self.move_speed * dt;
        ctx.move_character(Vec3::new(x * stride, -2.0 * dt, z * stride), dt);
        let me = ctx.entity();
        ctx.play_animation(me, if length > 0.1 { "Run" } else { "Idle" }, 0.2, true);
        if length > 0.1 {
            self.face_x = x / length;
            self.face_z = z / length;
            ctx.transform_mut().rotation =
                Quat::from_rotation_y((-self.face_x).atan2(-self.face_z));
        }

        self.cooldown = (self.cooldown - dt).max(0.0);
        let at = ctx.transform().translation;
        if !over && self.cooldown <= 0.0 && Self::pressed(ctx, who, "Interact") {
            self.cooldown = self.action_interval;
            let fire = ctx.find_entity("Campfire");
            let fire_at = fire
                .and_then(|f| ctx.transform_of(f))
                .map_or(Vec3::ZERO, |t| t.translation);
            let fx = fire_at.x - at.x;
            let fz = fire_at.z - at.z;
            let near_fire = fire.is_some() && fx * fx + fz * fz <= 9.0;
            if near_fire && self.wood > 0 {
                // A log on the fire.
                self.wood -= 1;
                if let Some(fire) = fire {
                    ctx.apply_effect(fire, "survival/log.effect.ron", false);
                }
                add_global(ctx, "logs", 1.0);
                ctx.play_sound("sounds/pickup.wav", 0.6);
            } else if self.wood < self.wood_max {
                // An axe blow at the first tree in reach.
                let mut chopped = false;
                for other in ctx.overlap_sphere(at, 1.6, LayerMask::ALL) {
                    if !chopped && ctx.has_tag(other, "Tree") {
                        chopped = true;
                        ctx.apply_effect(other, "survival/chop.effect.ron", false);
                    }
                }
                if chopped {
                    self.wood += 1;
                    add_global(ctx, "chops", 1.0);
                    ctx.play_sound("sounds/hit.wav", 0.7);
                }
            }
        }
        if !over && self.cooldown <= 0.0 && Self::pressed(ctx, who, "Attack") {
            // A blow with a burning brand at everything dark in front.
            self.cooldown = self.action_interval;
            ctx.play_sound("sounds/swing.wav", 0.6);
            let centre = Vec3::new(at.x + self.face_x * 1.0, at.y, at.z + self.face_z * 1.0);
            for other in ctx.overlap_sphere(centre, 1.3, LayerMask::ALL) {
                if ctx.has_tag(other, "Enemy") {
                    ctx.apply_effect(other, "survival/strike.effect.ron", false);
                    add_global(ctx, "hits", 1.0);
                }
            }
        }
        let name = format!("wood_{index}");
        ctx.set_global(&name, f64::from(self.wood));
    }
}

/// A tree to chop: it falls when its wood (an attribute) is gone.
#[derive(Component, Debug, Default)]
pub struct Tree {
    #[property]
    felled: bool,
}

impl Behaviour for Tree {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        if !self.felled && ctx.attribute(me, "wood").unwrap_or(0.0) <= 0.0 {
            self.felled = true;
            ctx.play_sound("sounds/break.wav", 0.8);
            let at = ctx.transform().translation;
            ctx.spawn_prefab(
                "effects/dust.ron",
                &Transform::from_xyz(at.x, at.y + 1.0, at.z),
            );
            ctx.despawn(me);
        }
    }
}

ackee::module!(
    "starter_survival_rust",
    [Campfire, Director, Shade, Survivor, Tree]
);
