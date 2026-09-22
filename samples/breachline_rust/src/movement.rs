//! Looking and moving: the deck, the ice, and the vacuum; and what the ground does to whoever
//! is standing on it.
//!
//! Every mission looks the same way - the mouse turns the head, the sights come up, the gun
//! trails behind - and they differ in what a mission's footing is. A deck is the walk the game
//! was built around. Ice is the same walk with the grip taken out of it, so that speed builds
//! and sheds slowly and a corner has to be planned for. Zero g takes the down away: there is
//! nothing to push off, so what there is instead is a velocity that thrust adds to, drag takes
//! from, and a wall stops.

use ackee::prelude::*;

use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::{Game, flat};

/// How far the player's feet are below the capsule's middle, which is what a transform is.
const FOOT_DROP: f32 = 0.9;

/// What is left of a velocity along one axis after a move that the world got in the way of:
/// asking for a metre and going nowhere means the wall took it.
fn stopped(want: f32, went: f32, dt: f32, velocity: f32) -> f32 {
    if dt > 0.0 && want.abs() > 1e-4 && went.abs() < want.abs() * 0.5 {
        went / dt
    } else {
        velocity
    }
}

fn inside(point: Vec3, lo: [f32; 3], hi: [f32; 3]) -> bool {
    point.x >= lo[0]
        && point.x <= hi[0]
        && point.y >= lo[1]
        && point.y <= hi[1]
        && point.z >= lo[2]
        && point.z <= hi[2]
}

impl Game {
    pub(crate) fn look_and_move(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let mode = self.level().movement;
        let aiming = self.look(ctx, dt);
        let before = ctx.transform().translation;
        let moving = match mode {
            Movement::ZeroG => self.float(ctx, dt),
            _ => self.walk(ctx, dt, aiming, mode == Movement::Ice),
        };
        ctx.transform_mut().rotation = Quat::from_rotation_y(self.yaw);
        // Nothing should get a player out of the level, but a fall must not be forever.
        let sector = &self.level().sectors[self.sector];
        if ctx.transform().translation.y < sector.lo[1] - 8.0 {
            let entry = sector.entry;
            ctx.set_transform(&flat(entry[0], entry[1], entry[2]));
            self.vertical_velocity = 0.0;
            self.drift = Vec3::ZERO;
        }
        if dt > 0.0 {
            self.velocity = (ctx.transform().translation - before) / dt;
        }
        if mode != Movement::ZeroG {
            self.footsteps(ctx, dt);
        }
        self.settle(ctx, dt, moving, mode);
        self.run_hazards(ctx, dt);
        self.run_pads(ctx, dt);
    }

    /// The head and the sights: everything about a mission's footing that is not the footing.
    /// Returns whether the sights are up.
    fn look(&mut self, ctx: &mut Context<'_>, dt: f32) -> bool {
        let weapon = &WEAPONS[self.weapon];
        // The sights come up while Aim is held, unless the hands are busy with something else.
        let aiming = self.settings.down(ctx, Action::Aim)
            && self.reload_timer <= 0.0
            && self.switch_timer <= 0.0
            && self.melee_timer <= 0.0
            && self.dash_timer <= 0.0;
        self.aim = if aiming {
            (self.aim + AIM_RATE * dt).min(1.0)
        } else {
            (self.aim - AIM_RATE * dt).max(0.0)
        };

        let mouse = ctx.mouse_delta();
        // Zoomed in, the same sweep of the mouse would cross more of the picture: the turn
        // narrows with the view, so that it crosses as much of it as ever.
        let zoom = 1.0 - self.aim * (1.0 - weapon.zoom);
        let turn = LOOK_RADIANS * self.settings.sensitivity * zoom;
        let keys = |ctx: &Context<'_>, negative: Key, positive: Key| {
            f32::from(u8::from(ctx.key_down(positive)))
                - f32::from(u8::from(ctx.key_down(negative)))
        };
        let key_turn = KEY_LOOK_SPEED * zoom * dt;
        self.yaw -= mouse.x * turn + keys(ctx, Key::Left, Key::Right) * key_turn;
        self.yaw = crate::wrap(self.yaw);
        let up = if self.settings.invert_y { 1.0 } else { -1.0 };
        self.pitch += mouse.y * turn * up + keys(ctx, Key::Down, Key::Up) * key_turn;
        self.pitch = self.pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT);
        // The gun trails a turn of the head, and catches up.
        let trail = (Vec2::new(-mouse.x, -mouse.y * up) * 0.0009).clamp_length_max(0.035);
        self.sway += (trail - self.sway) * (dt * 10.0).min(1.0);
        aiming
    }

    /// The way the keys are asking to go along the deck, and how far across it is being asked.
    fn wish(&self, ctx: &Context<'_>) -> (Vec3, f32, f32) {
        let held = |action: Action| f32::from(u8::from(self.settings.down(ctx, action)));
        let ahead = held(Action::Forward) - held(Action::Back);
        let across = held(Action::Right) - held(Action::Left);
        let forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos());
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let mut direction = forward * ahead + right * across;
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }
        (direction, ahead, across)
    }

    /// A deck, with or without grip. Returns whether the player is going anywhere.
    fn walk(&mut self, ctx: &mut Context<'_>, dt: f32, aiming: bool, icy: bool) -> bool {
        let gravity = self.level().gravity;
        let (direction, ahead, _) = self.wish(ctx);
        let forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos());
        self.sprinting = self.settings.down(ctx, Action::Sprint)
            && ahead > 0.0
            && self.reload_timer <= 0.0
            && !aiming;
        let speed = if self.sprinting {
            SPRINT_SPEED
        } else {
            WALK_SPEED * (1.0 - self.aim * (1.0 - AIM_WALK))
        };

        // A dash goes the way the player is going, or the way they face if they are going
        // nowhere.
        self.dash_cooldown = (self.dash_cooldown - dt).max(0.0);
        if self.settings.pressed(ctx, Action::Dash) && self.dash_cooldown <= 0.0 {
            self.dash_direction = if direction.length() > 0.1 {
                direction.normalize()
            } else {
                forward
            };
            self.dash_timer = DASH_SECONDS;
            self.dash_cooldown = DASH_COOLDOWN;
            self.sound(ctx, "dash", 0.55);
        }
        // Out of doors, the wind is part of where the player is going: on ice it is what the
        // slide is asked to reach, so a gale arrives at the acceleration the ice allows and a
        // player standing still is carried off by it; on a deck it is a lean on the walk.
        let wanted = direction * speed + self.wind_carry();
        // On ice the walk only leans on what it is standing on: the speed it has follows the
        // speed it wants, and follows it slowly, which is what makes a corner cost something.
        let mut planar = if icy {
            let rate = if direction.length() > 0.1 {
                ICE_GRIP
            } else {
                ICE_SLIDE
            };
            let slide = Vec3::new(self.drift.x, 0.0, self.drift.z);
            self.drift = slide + (wanted - slide).clamp_length_max(rate * dt);
            self.drift
        } else {
            self.drift = Vec3::ZERO;
            wanted
        };
        self.vertical_velocity -= gravity * dt;
        if self.dash_timer > 0.0 {
            self.dash_timer -= dt;
            planar = self.dash_direction * DASH_SPEED;
            if icy {
                self.drift = planar;
            }
            // Level while it lasts: a dash off a jump carries, and one along the deck stays on
            // it.
            self.vertical_velocity = self.vertical_velocity.max(0.0);
        }

        // A jump asked for a moment early, or a moment after the deck ran out, is still a jump.
        // How high it goes is the level's gravity's business, not the jump's.
        self.jump_buffer = (self.jump_buffer - dt).max(0.0);
        self.coyote = if self.grounded {
            COYOTE_TIME
        } else {
            (self.coyote - dt).max(0.0)
        };
        if self.settings.pressed(ctx, Action::Jump) {
            self.jump_buffer = JUMP_BUFFER;
        }
        if self.jump_buffer > 0.0 && self.coyote > 0.0 {
            self.vertical_velocity = JUMP_SPEED;
            self.jump_buffer = 0.0;
            self.coyote = 0.0;
        }

        let (falling, was_grounded) = (self.vertical_velocity, self.grounded);
        let desired = planar * dt + Vec3::new(0.0, self.vertical_velocity * dt, 0.0);
        let before = ctx.transform().translation;
        if let Some(movement) = ctx.move_character(desired, dt) {
            self.grounded = movement.grounded;
            if self.grounded && self.vertical_velocity < 0.0 {
                self.vertical_velocity = -1.0;
            }
        }
        if icy {
            // A wall takes what it stops, or the slide would go on pressing into it for ever.
            let went = ctx.transform().translation - before;
            self.drift.x = stopped(desired.x, went.x, dt, self.drift.x);
            self.drift.z = stopped(desired.z, went.z, dt, self.drift.z);
        }
        if self.grounded && !was_grounded && falling < -4.0 {
            let weight = ((-falling - 4.0) / 8.0).clamp(0.0, 1.0);
            self.land_dip = 0.06 + weight * 0.16;
            self.sound(ctx, "land", 0.3 + weight * 0.4);
        }
        direction.length() > 0.1
    }

    /// No down: a velocity, thrust along the view, and drag. Returns whether it is thrusting.
    fn float(&mut self, ctx: &mut Context<'_>, dt: f32) -> bool {
        let held = |action: Action| f32::from(u8::from(self.settings.down(ctx, action)));
        let view = self.view_direction();
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        // Forward and back are along the whole of the view, up and down along the ship's own:
        // there is no horizon out here, but there is still a way to hold still and rise.
        let mut push = view * (held(Action::Forward) - held(Action::Back))
            + right * (held(Action::Right) - held(Action::Left))
            + Vec3::Y * (held(Action::Jump) - held(Action::Sprint));
        if push.length() > 1.0 {
            push = push.normalize();
        }
        let thrusting = push.length() > 0.01;
        self.sprinting = false;
        self.grounded = false;

        self.dash_cooldown = (self.dash_cooldown - dt).max(0.0);
        self.dash_timer = (self.dash_timer - dt).max(0.0);
        if self.settings.pressed(ctx, Action::Dash) && self.dash_cooldown <= 0.0 {
            self.drift += view * DRIFT_DASH;
            self.dash_timer = DASH_SECONDS;
            self.dash_cooldown = DASH_COOLDOWN;
            self.sound(ctx, "dash", 0.55);
        }
        // Drag is gentle enough to drift on and strong enough to stop with.
        self.drift *= (1.0 - DRIFT_DRAG * dt).max(0.0);
        if thrusting {
            // The thrust cannot push past the top speed - but a dash or a pad can, and what it
            // gave is not taken back by holding a key.
            let ceiling = DRIFT_SPEED.max(self.drift.length());
            self.drift = (self.drift + push * THRUST * dt).clamp_length_max(ceiling);
            self.thruster_timer -= dt;
            if self.thruster_timer <= 0.0 {
                self.thruster_timer = THRUSTER_INTERVAL;
                self.sound(ctx, "thruster", 0.35);
            }
        } else {
            self.thruster_timer = 0.0;
        }

        let before = ctx.transform().translation;
        let desired = self.drift * dt;
        ctx.move_character(desired, dt);
        let went = ctx.transform().translation - before;
        self.drift.x = stopped(desired.x, went.x, dt, self.drift.x);
        self.drift.y = stopped(desired.y, went.y, dt, self.drift.y);
        self.drift.z = stopped(desired.z, went.z, dt, self.drift.z);
        self.vertical_velocity = self.drift.y;
        thrusting
    }

    /// The walk cycle: half a turn of it is a footfall, on whatever the level is made of.
    fn footsteps(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let pace = Vec3::new(self.velocity.x, 0.0, self.velocity.z).length();
        if self.grounded && pace > 0.5 && self.dash_timer <= 0.0 {
            let footfalls = |stride: f32| (stride / std::f32::consts::PI).floor();
            let next = self.stride + pace * dt * 2.2;
            if footfalls(next) != footfalls(self.stride) {
                let volume = if self.sprinting { 0.32 } else { 0.2 };
                let step = self.level().footstep;
                self.sound(ctx, step, volume);
            }
            self.stride = next % std::f32::consts::TAU;
        }
    }

    /// What settles after a step: the dip of a landing, the shake of a blast, how loose the
    /// gun is, and the torch.
    fn settle(&mut self, ctx: &mut Context<'_>, dt: f32, moving: bool, mode: Movement) {
        self.land_dip *= (1.0 - dt * 9.0).max(0.0);
        self.shake *= (1.0 - dt * 6.0).max(0.0);

        let mut rest = WEAPONS[self.weapon].spread_rest;
        if mode == Movement::ZeroG {
            // Nothing to brace against: a hand on the thruster costs about what a jog does.
            if moving {
                rest += 1.2;
            }
        } else if !self.grounded {
            rest += 2.0;
        } else if self.sprinting {
            rest += 1.5;
        } else if moving {
            rest += 0.4;
        }
        // Sights steady the gun, and most of all the ones that were loose to begin with.
        rest *= 1.0 - self.aim * (1.0 - AIM_SPREAD);
        self.spread = (self.spread - SPREAD_RECOVERY * dt).max(rest);
        self.kick = (self.kick - KICK_RECOVERY * dt).max(0.0);

        if self.settings.pressed(ctx, Action::Flashlight) {
            self.flashlight_on = !self.flashlight_on;
            self.sound(ctx, "click", 0.4);
        }
    }

    /// Standing in something that eats through a suit: it costs health a second, the shield
    /// takes it first like anything else, and there is no arrow to point at - it is underfoot.
    fn run_hazards(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;
        let damage: f32 = self
            .level()
            .hazards
            .iter()
            .filter(|hazard| inside(player, hazard.lo, hazard.hi))
            .map(|hazard| hazard.damage)
            .sum();
        self.in_hazard = damage > 0.0;
        if !self.in_hazard {
            self.burn_timer = 0.0;
            return;
        }
        self.burn_player(ctx, damage * dt);
        self.burn_timer -= dt;
        if self.burn_timer <= 0.0 {
            self.burn_timer = BURN_INTERVAL;
            self.sound(ctx, "burn", 0.5);
        }
    }

    /// A pad under the feet throws whoever is on it, and will not throw them again at once:
    /// a pad is a way up, not a way to hover.
    fn run_pads(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.pad_guard = (self.pad_guard - dt).max(0.0);
        if self.pad_guard > 0.0 {
            return;
        }
        let player = ctx.transform().translation;
        let feet = player.y - FOOT_DROP;
        let boost = self.level().pads.iter().find_map(|pad| {
            let at = Vec3::from(pad.at);
            let near = (player.x - at.x).hypot(player.z - at.z) < PAD_RADIUS
                && (feet - at.y).abs() < PAD_HEIGHT;
            near.then_some(pad.boost)
        });
        if let Some(boost) = boost {
            self.set_lift(boost);
            self.pad_guard = PAD_GUARD;
            self.sound(ctx, "jump_pad", 0.7);
        }
    }

    /// Throws the player upwards, whatever the mission's footing is.
    fn set_lift(&mut self, speed: f32) {
        self.vertical_velocity = speed;
        if self.level().movement == Movement::ZeroG {
            self.drift.y = speed;
        }
        self.grounded = false;
        self.coyote = 0.0;
    }
}
