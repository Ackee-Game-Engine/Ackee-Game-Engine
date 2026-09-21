//! Shooting and being shot at: the weapons, the machines, the Warden, bolts and explosions.

use ackee::prelude::*;

use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::{Game, flat, moved, wrap};

/// What a ray's hit entity turns out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Machine(usize),
    Warden,
    Node(usize),
    Barrel(usize),
    Crate,
    /// One of the level's own targets: what an `Objective::Destroy` destroys.
    Objective(usize),
}

/// How a machine came to be hurt, which decides what hurting it is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Shot,
    /// A shot to the eye.
    Crit,
    Melee,
    Blast,
    /// Its own doing: a crawler's charge going off, or the Warden taking its guard with it.
    /// Nothing is scored and nothing is left behind.
    Own,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Machine {
    pub root: Entity,
    /// The part of a turret that turns; null for everything else.
    pub head: Entity,
    /// The part that glows, and where it rests in the machine. It swells before a shot, and a
    /// shot that lands on it counts double.
    pub eye: Entity,
    pub eye_rest: Transform,
    /// The part of the later kinds that is the machine itself, and where it belongs. A stalker
    /// under its cloak has nothing there to see, which is what putting this somewhere else is.
    pub body: Entity,
    pub body_rest: Transform,
    /// A lancer's thread of light: parked, until it is aiming down it.
    pub sight: Entity,
    pub kind: usize,
    pub sector: usize,
    pub alive: bool,
    pub awake: bool,
    pub health: f32,
    pub home: Vec3,
    /// The height of the ground it stands or hovers over, which is what its own height is
    /// measured from. Out of doors it is asked of the terrain as the machine moves.
    pub ground: f32,
    pub cooldown: f32,
    pub burst_left: u32,
    /// Which way a scout circles, and a crawler slides along a wall; and how long it has left.
    pub side: f32,
    pub side_timer: f32,
    /// A crawler's fuse: counting down once lit.
    pub fuse: f32,
    pub yaw: f32,
    /// How far a turret's head is tipped.
    pub pitch: f32,
    pub phase: f32,
    /// A turret's warning before its burst, counting down.
    pub windup: f32,
    /// How swollen the eye has been drawn, 0 to 1, so it is only redrawn when that changes.
    pub swell: f32,
    /// Seconds left of the twitch a hit gives it.
    pub flinch: f32,
    /// Damage taken lately, draining away, and seconds until it can be staggered again.
    pub recent: f32,
    pub steady: f32,
    /// What a lancer has its shot lined up on. It follows the player for the first part of the
    /// charge and is left where it was for the rest, so that moving after the lock works.
    pub aim: Vec3,
    /// Whether a stalker is under its cloak, and how long it has gone unseen: three seconds of
    /// that, or enough distance, and it pulls the cloak back over itself.
    pub cloaked: bool,
    pub unseen: f32,
    /// Seconds a mite or a stalker spends off the player after it has landed a blow: neither
    /// of them stands there trading, and a player who has backed into a corner still gets the
    /// moment they need to turn round.
    pub retreat: f32,
}

/// Something a destroyed machine left behind: 0 health, 1 ammunition.
#[derive(Debug, Default, Clone)]
pub(crate) struct Drop {
    pub entity: Entity,
    pub kind: usize,
    pub active: bool,
    pub at: Vec3,
    pub life: f32,
}

/// What a machine can tell about the player this frame: eight arguments the kinds in
/// `machines.rs` would otherwise each have to be handed.
pub(crate) struct Sense {
    pub to_player: Vec3,
    pub flat_to: Vec3,
    /// What the machines around it are pushing it away with.
    pub apart: Vec3,
    pub distance: f32,
    pub sight: bool,
    /// What the difficulty multiplies a rate of fire by, and how much of the full lead on a
    /// moving player it takes.
    pub pace: f32,
    pub lead: f32,
    pub dt: f32,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Bolt {
    pub entity: Entity,
    pub active: bool,
    pub at: Vec3,
    pub velocity: Vec3,
    pub damage: f32,
    pub life: f32,
}

pub(crate) fn horizontal(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// 0 below `from`, 1 above `to`, and eased between.
fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The rotation that points an entity's -Z along `direction`.
pub(crate) fn facing(direction: Vec3) -> Quat {
    let direction = direction.normalize_or_zero();
    if direction == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let yaw = (-direction.x).atan2(-direction.z);
    let pitch = direction.y.clamp(-1.0, 1.0).asin();
    Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch)
}

impl Game {
    // ----- Weapons -------------------------------------------------------------------------

    pub(crate) fn run_weapon(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.cooldown = (self.cooldown - dt).max(0.0);
        self.hit_marker = (self.hit_marker - dt).max(0.0);
        self.kill_marker = (self.kill_marker - dt).max(0.0);
        self.crit_marker = (self.crit_marker - dt).max(0.0);
        self.focus_timer = (self.focus_timer - dt).max(0.0);
        if self.chain_timer > 0.0 {
            self.chain_timer -= dt;
            if self.chain_timer <= 0.0 {
                self.chain = 0;
            }
        }
        for popup in &mut self.popups {
            popup.1 -= dt;
        }
        self.popups.retain(|popup| popup.1 > 0.0);

        // What the crosshair is on, for the HUD to say so.
        let eye = self.eye(ctx);
        let ahead = ctx.raycast_layers(
            eye,
            self.view_direction(),
            120.0,
            None,
            LayerMask(self.shot_mask),
        );
        self.on_target = match ahead.and_then(|hit| self.targets.get(&hit.entity)) {
            Some(Target::Machine(_)) => true,
            Some(Target::Objective(index)) => self
                .target_health
                .get(*index)
                .is_some_and(|left| *left > 0.0),
            Some(Target::Node(_)) => self.warden_phase == 1,
            Some(Target::Warden) => self.warden_phase == 2,
            _ => false,
        };

        let mut wanted = None;
        for (slot, action) in [Action::Weapon1, Action::Weapon2, Action::Weapon3]
            .into_iter()
            .enumerate()
        {
            if self.settings.pressed(ctx, action) {
                wanted = Some(slot);
            }
        }
        if self.settings.pressed(ctx, Action::NextWeapon) {
            wanted = (1..=3)
                .map(|step| (self.weapon + step) % 3)
                .find(|slot| self.owned[*slot]);
        }
        if let Some(slot) = wanted
            && slot != self.weapon
            && self.owned[slot]
        {
            self.switch_to(slot);
        }

        if self.switch_timer > 0.0 {
            self.switch_timer = (self.switch_timer - dt).max(0.0);
            return;
        }
        // Hands that are swinging the gun are not firing it.
        if self.melee_timer > 0.0 {
            return;
        }
        let weapon = &WEAPONS[self.weapon];
        if self.reload_timer > 0.0 {
            self.reload_timer -= dt;
            if self.reload_timer <= 0.0 {
                let load = (weapon.magazine - self.mag[self.weapon]).min(self.reserve[self.weapon]);
                self.mag[self.weapon] += load;
                self.reserve[self.weapon] -= load;
                self.reload_timer = 0.0;
            }
            return;
        }
        let can_reload = self.mag[self.weapon] < weapon.magazine && self.reserve[self.weapon] > 0;
        if self.settings.pressed(ctx, Action::Reload) && can_reload {
            self.start_reload(ctx);
            return;
        }

        // A held trigger fires every weapon as fast as it will go: a press that came a moment
        // before the gun was ready is not thrown away.
        if !self.settings.down(ctx, Action::Fire) || self.cooldown > 0.0 {
            return;
        }
        if self.mag[self.weapon] <= 0 {
            if can_reload {
                self.start_reload(ctx);
            } else {
                // Dry: draw whatever still has something in it, and failing that say what is left.
                let loaded = (1..3)
                    .map(|step| (self.weapon + step) % 3)
                    .find(|slot| self.owned[*slot] && self.mag[*slot] + self.reserve[*slot] > 0);
                if let Some(slot) = loaded {
                    self.sound(ctx, "empty", 0.6);
                    self.switch_to(slot);
                } else if self.settings.pressed(ctx, Action::Fire) {
                    self.sound(ctx, "empty", 0.6);
                    let key = self.settings.key_name(Action::Melee);
                    self.say(format!("Out of ammunition - strike with [{key}]"));
                }
            }
            return;
        }

        self.mag[self.weapon] -= 1;
        self.cooldown = weapon.interval;
        self.shots += 1;
        self.flash_timer = 0.05;
        self.sound(ctx, weapon.sound, 0.55);
        let view = self
            .dev_aim(ctx, eye)
            .unwrap_or_else(|| self.view_direction());
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let up = right.cross(view).normalize_or_zero();
        // Where the tracer starts: at the hip, or under the eye when the sights are up.
        let hip = 1.0 - self.aim;
        let muzzle = eye + view * 0.75 + right * (0.17 * hip) - up * (0.06 + 0.07 * hip);
        let mut landed = false;
        for _ in 0..weapon.pellets {
            // A point in a disc, so the spread is a cone and not a square.
            let angle = ctx.random_range(0.0, std::f32::consts::TAU);
            let radius = self.spread.to_radians().tan() * (ctx.random() as f32).sqrt();
            let direction =
                (view + right * (angle.cos() * radius) + up * (angle.sin() * radius)).normalize();
            landed |= self.fire_ray(ctx, eye, muzzle, direction);
        }
        if landed {
            self.hits += 1;
        }
        self.spread = (self.spread + weapon.bloom).min(weapon.spread_max);
        self.kick = (self.kick + weapon.kick).min(9.0);
        if self.mag[self.weapon] == 0 && self.reserve[self.weapon] > 0 {
            self.start_reload(ctx);
        }
    }

    /// In dev mode, the way to the nearest thing worth shooting that the eye can see.
    fn dev_aim(&self, ctx: &Context<'_>, eye: Vec3) -> Option<Vec3> {
        if !self.dev {
            return None;
        }
        let mut targets: Vec<Entity> = self
            .machines
            .iter()
            .filter(|m| m.alive)
            .map(|m| m.root)
            .collect();
        // What the level asks to be destroyed is worth shooting too, or a replay could never
        // answer an `Objective::Destroy`.
        targets.extend(
            self.target_health
                .iter()
                .enumerate()
                .filter(|(_, left)| **left > 0.0)
                .map(|(index, _)| self.handles.targets[index]),
        );
        match self.warden_phase {
            1 => targets.extend(
                (0..4)
                    .filter(|i| self.node_health[*i] > 0.0)
                    .map(|i| self.handles.nodes[i]),
            ),
            2 => targets.push(self.handles.warden),
            _ => {}
        }
        targets
            .into_iter()
            .filter_map(|entity| ctx.transform_of(entity).map(|t| t.translation))
            .filter(|at| self.sees(ctx, eye, *at))
            .min_by(|a, b| a.distance(eye).total_cmp(&b.distance(eye)))
            .map(|at| (at - eye).normalize_or_zero())
    }

    pub(crate) fn switch_to(&mut self, slot: usize) {
        self.weapon = slot;
        self.switch_timer = SWITCH_TIME;
        self.reload_timer = 0.0;
        self.spread = WEAPONS[slot].spread_rest;
    }

    fn start_reload(&mut self, ctx: &mut Context<'_>) {
        self.reload_timer = WEAPONS[self.weapon].reload;
        self.sound(ctx, "reload", 0.6);
    }

    /// One ray of a shot. True if it hurt something. A piercing shot carries on through the
    /// machines it hits until the ship stops it.
    fn fire_ray(
        &mut self,
        ctx: &mut Context<'_>,
        eye: Vec3,
        muzzle: Vec3,
        direction: Vec3,
    ) -> bool {
        let weapon = &WEAPONS[self.weapon];
        let mask = LayerMask(self.shot_mask);
        let mut from = eye;
        let mut exclude = None;
        let mut landed = false;
        let mut end = eye + direction * 120.0;
        for _ in 0..=weapon.pierce {
            let Some(hit) = ctx.raycast_layers(from, direction, 120.0, exclude, mask) else {
                break;
            };
            end = hit.point;
            let mut damage = weapon.damage;
            if weapon.pellets > 1 {
                // Pellets lose half of what they carry between eight metres and twenty.
                damage *= 1.0 - 0.5 * smoothstep(8.0, 20.0, hit.point.distance(eye));
            }
            let target = self.targets.get(&hit.entity).copied();
            match target {
                Some(Target::Machine(index)) => {
                    let crit = self.machines[index].alive
                        && self.eye_of(ctx, index).is_some_and(|at| {
                            at.distance(hit.point) < CRIT_RADIUS[self.machines[index].kind]
                        });
                    // An aegis's shield is a wall as far as a shot is concerned: it stops
                    // there, it does nothing, and it does not count as a hit either.
                    if self.deflected(ctx, index, eye, crit) {
                        self.deflect(ctx, hit.point);
                        break;
                    }
                    if crit {
                        // Counted and heard once a trigger pull, however many pellets found the
                        // eye: the marker is at its full 0.2 only in the frame it was set.
                        if self.crit_marker < 0.2 {
                            self.crits += 1;
                            self.sound(ctx, "crit", 0.45);
                        }
                        self.crit_marker = 0.2;
                        self.damage_machine(ctx, index, damage * CRIT_DAMAGE, hit.point, Hit::Crit);
                    } else {
                        self.damage_machine(ctx, index, damage, hit.point, Hit::Shot);
                    }
                    landed = true;
                }
                Some(Target::Objective(index)) => {
                    landed |= self.damage_target(ctx, index, damage, hit.point);
                }
                Some(Target::Warden) => landed |= self.damage_warden(ctx, damage, hit.point),
                Some(Target::Node(index)) => {
                    self.damage_node(ctx, index, damage, hit.point);
                    landed = true;
                }
                Some(Target::Barrel(index)) => {
                    // A moment's fuse, so a chain of barrels goes off as a chain.
                    if self.barrel_fuses[index] <= 0.0 {
                        self.barrel_fuses[index] = 0.05;
                    }
                    landed = true;
                }
                Some(Target::Crate) => {
                    ctx.apply_impulse_at_point(hit.entity, direction * 9.0, hit.point);
                    self.spark(ctx, hit.point, 6);
                }
                None => self.spark(ctx, hit.point + hit.normal * 0.03, 8),
            }
            // Only machines let a shot through.
            if !matches!(
                target,
                Some(Target::Machine(_) | Target::Node(_) | Target::Warden | Target::Objective(_))
            ) {
                break;
            }
            exclude = Some(hit.entity);
            from = hit.point + direction * 0.05;
            end = eye + direction * 120.0;
        }
        self.tracer(ctx, muzzle, end, weapon.tracer, weapon.pierce > 0);
        if landed {
            self.hit_marker = 0.12;
        }
        landed
    }

    fn tracer(&mut self, ctx: &mut Context<'_>, from: Vec3, to: Vec3, seconds: f32, thick: bool) {
        // A sweep of the Overmind's beam has the end of the pool to itself: a tracer two things
        // are drawing at once is a tracer that flickers.
        let pool = self.tracer_pool();
        let index = self.next_tracer.min(pool - 1);
        self.next_tracer = (index + 1) % pool;
        let length = from.distance(to).max(0.1);
        let width = if thick { 0.06 } else { 0.018 };
        ctx.set_transform_of(
            self.handles.tracers[index],
            &Transform {
                translation: (from + to) * 0.5,
                rotation: facing(to - from),
                scale: Vec3::new(width, width, length),
            },
        );
        self.tracer_timers[index] = seconds;
    }

    pub(crate) fn spark(&mut self, ctx: &mut Context<'_>, at: Vec3, count: u32) {
        let index = self.next_spark;
        self.next_spark = (index + 1) % self.handles.sparks.len();
        let emitter = self.handles.sparks[index];
        ctx.set_transform_of(emitter, &flat(at.x, at.y, at.z));
        ctx.burst_particles(emitter, count);
    }

    // ----- Damage --------------------------------------------------------------------------

    /// Where a machine's eye is in the world: the point a shot has to land near to count double.
    fn eye_of(&self, ctx: &Context<'_>, index: usize) -> Option<Vec3> {
        let machine = &self.machines[index];
        let transform = ctx.transform_of(machine.root)?;
        let offset = Vec3::from(EYES[machine.kind]);
        Some(if machine.kind == TURRET {
            // The head is what turns, and the game is what turns it.
            let head = Quat::from_rotation_y(machine.yaw) * Quat::from_rotation_x(machine.pitch);
            transform.translation + Vec3::new(0.0, HEAD_HEIGHT, 0.0) + head * offset
        } else {
            transform.translation + transform.rotation * offset
        })
    }

    pub(crate) fn damage_machine(
        &mut self,
        ctx: &mut Context<'_>,
        index: usize,
        amount: f32,
        at: Vec3,
        how: Hit,
    ) {
        let machine = &mut self.machines[index];
        if !machine.alive {
            return;
        }
        let kind = machine.kind;
        machine.health -= amount;
        machine.awake = true;
        machine.flinch = 0.18;
        // Enough of it at once puts off whatever the machine was about to do.
        machine.recent += amount;
        if machine.recent >= MACHINES[kind].health * STAGGER_SHARE
            && machine.steady <= 0.0
            && machine.fuse <= 0.0
        {
            machine.recent = 0.0;
            machine.steady = STAGGER_REST;
            machine.cooldown = machine.cooldown.max(STAGGER_SECONDS + WINDUP);
            machine.windup = 0.0;
            machine.burst_left = 0;
        }
        let dead = machine.health <= 0.0;
        self.spark(ctx, at, if how == Hit::Crit { 18 } else { 10 });
        if how != Hit::Own {
            self.focus = Some(Target::Machine(index));
            self.focus_timer = 2.5;
        }
        if !dead {
            self.sound_at(ctx, "hit", 0.5, at);
            return;
        }
        let centre = ctx
            .transform_of(self.machines[index].root)
            .map_or(at, |t| t.translation);
        self.park_machine(ctx, index);
        self.kills += 1;
        if how != Hit::Own {
            self.kill_marker = 0.25;
            self.score_kill(ctx, MACHINES[kind].score, how == Hit::Crit);
            self.leave_drop(ctx, centre, how);
        }
        if kind == CRAWLER {
            // Its charge goes off whether it got to the player or not.
            self.explode(ctx, centre, CRAWLER_BLAST, MACHINES[CRAWLER].damage);
        } else {
            self.boom(ctx, centre, 40);
            self.sound_at(ctx, "kill", 0.8, centre);
        }
    }

    /// Scores a kill. Kills that follow one another closely are a chain, and each is worth more
    /// than the last; one through the eye is worth more again.
    pub(crate) fn score_kill(&mut self, ctx: &mut Context<'_>, base: u32, crit: bool) {
        self.chain = if self.chain_timer > 0.0 {
            self.chain + 1
        } else {
            1
        };
        self.chain_timer = CHAIN_SECONDS;
        self.best_chain = self.best_chain.max(self.chain);
        let mut worth = base as f32 * self.chain_multiplier();
        if crit {
            worth *= 1.0 + CRIT_BONUS;
        }
        let worth = worth.round() as u32;
        self.score += worth;
        let text = match (crit, self.chain > 1) {
            (true, true) => format!("+{worth}  EYE SHOT  x{:.2}", self.chain_multiplier()),
            (true, false) => format!("+{worth}  EYE SHOT"),
            (false, true) => format!("+{worth}  x{:.2}", self.chain_multiplier()),
            (false, false) => format!("+{worth}"),
        };
        self.popups.push((text, 1.4));
        if self.popups.len() > 5 {
            self.popups.remove(0);
        }
        if self.chain > 1 && self.chain <= CHAIN_MAX + 1 {
            self.sound(ctx, "chain", 0.3 + 0.04 * self.chain as f32);
        }
    }

    pub(crate) fn chain_multiplier(&self) -> f32 {
        1.0 + self.chain.saturating_sub(1).min(CHAIN_MAX) as f32 * CHAIN_STEP
    }

    // ----- What machines leave behind ----------------------------------------------------------

    /// How short the player is of health and of ammunition, each 0 to 1.
    fn needs(&self) -> (f32, f32) {
        let (mut have, mut room) = (0, 0);
        for (slot, weapon) in WEAPONS.iter().enumerate() {
            if self.owned[slot] {
                have += self.mag[slot] + self.reserve[slot];
                room += weapon.magazine + weapon.reserve_max;
            }
        }
        (
            1.0 - (self.health / MAX_HEALTH).clamp(0.0, 1.0),
            1.0 - (have as f32 / room.max(1) as f32).clamp(0.0, 1.0),
        )
    }

    /// Perhaps leaves something where a machine died. The shorter the player is of a thing the
    /// likelier it is; and a machine struck down by hand always leaves what is needed most,
    /// which is what makes the strike worth the risk when the magazines are empty.
    fn leave_drop(&mut self, ctx: &mut Context<'_>, at: Vec3, how: Hit) {
        let (health, ammo) = self.needs();
        let kind = if how == Hit::Melee {
            usize::from(ammo >= health)
        } else {
            let roll = ctx.random() as f32;
            // Nothing for a player who is short of nothing, or the pickups about the ship
            // would never be worth the walk.
            let health_chance = 0.5 * health;
            let ammo_chance = 0.6 * ammo;
            if roll < health_chance {
                0
            } else if roll < health_chance + ammo_chance {
                1
            } else {
                return;
            }
        };
        let Some(drop) = self.drops.iter_mut().find(|d| d.kind == kind && !d.active) else {
            return;
        };
        drop.active = true;
        drop.at = Vec3::new(at.x, 0.6, at.z);
        drop.life = DROP_SECONDS;
    }

    /// Whether a drop of `kind` would do the player any good, and what it does if `take` is set.
    fn use_drop(&mut self, kind: usize, take: bool) -> bool {
        if kind == 0 {
            if self.health >= MAX_HEALTH {
                return false;
            }
            if take {
                self.health = (self.health + DROP_HEALTH).min(MAX_HEALTH);
            }
            return true;
        }
        let mut any = false;
        for (slot, weapon) in WEAPONS.iter().enumerate() {
            if !self.owned[slot] || self.reserve[slot] >= weapon.reserve_max {
                continue;
            }
            any = true;
            if take {
                let share = if slot == self.weapon {
                    DROP_AMMO_SHARE
                } else {
                    DROP_AMMO_OTHERS
                };
                let rounds = ((weapon.pickup as f32 * share).ceil() as i32).max(1);
                self.reserve[slot] = (self.reserve[slot] + rounds).min(weapon.reserve_max);
            }
        }
        any
    }

    pub(crate) fn run_drops(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;
        for index in 0..self.drops.len() {
            if !self.drops[index].active {
                continue;
            }
            let mut drop = self.drops[index].clone();
            drop.life -= dt;
            let gap = horizontal(player - drop.at);
            let distance = gap.length();
            let wanted = self.use_drop(drop.kind, false);
            if wanted && distance < 0.9 {
                self.use_drop(drop.kind, true);
                self.sound(ctx, "scrap", 0.6);
                drop.life = 0.0;
            } else if wanted && distance < DROP_MAGNET {
                // Close enough, it comes to the player: nobody should have to stop fighting to
                // walk over a thing the size of a fist.
                drop.at += gap / distance * (10.0 * dt).min(distance);
            }
            if drop.life <= 0.0 {
                drop.active = false;
                self.park_drop(ctx, index);
            } else {
                // About to go, it blinks.
                let blink = drop.life < 4.0 && (drop.life * 6.0).fract() < 0.35;
                let y = if blink {
                    PARK_Y
                } else {
                    drop.at.y + (self.clock * 3.0 + index as f32).sin() * 0.08
                };
                ctx.set_transform_of(
                    drop.entity,
                    &Transform {
                        rotation: Quat::from_rotation_y(self.clock * 2.5 + index as f32),
                        ..flat(drop.at.x, y, drop.at.z)
                    },
                );
            }
            self.drops[index] = drop;
        }
    }

    fn park_drop(&self, ctx: &mut Context<'_>, index: usize) {
        let slot = index as f32 * 1.5;
        ctx.set_transform_of(self.drops[index].entity, &flat(slot, PARK_Y, -40.0));
    }

    // ----- Melee -------------------------------------------------------------------------------

    /// A strike with the stock. It needs no ammunition, it shoves what it hits, and a machine it
    /// finishes always leaves something behind.
    pub(crate) fn run_melee(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.melee_timer = (self.melee_timer - dt).max(0.0);
        if !self.settings.pressed(ctx, Action::Melee)
            || self.melee_timer > 0.0
            || self.switch_timer > 0.0
        {
            return;
        }
        self.melee_timer = MELEE_SECONDS;
        self.reload_timer = 0.0;
        self.sound(ctx, "melee", 0.6);

        let eye = self.eye(ctx);
        let view = self.view_direction();
        // The nearest machine in front, within reach and in sight. A cone rather than a ray: a
        // swing is not a shot, and should not have to be aimed like one.
        let struck = (0..self.machines.len())
            .filter(|index| self.machines[*index].alive)
            .filter_map(|index| {
                let centre = ctx.transform_of(self.machines[index].root)?.translation;
                let gap = centre - eye;
                let distance = gap.length();
                let reach = MELEE_RANGE
                    + if self.machines[index].kind == BULWARK {
                        0.5
                    } else {
                        0.0
                    };
                (distance < reach
                    && gap.normalize_or_zero().dot(view) > MELEE_CONE
                    && self.sees(ctx, eye, centre))
                .then_some((index, centre, distance))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((index, centre, _)) = struck {
            let point = centre - view * 0.4;
            // A swing comes from in front by definition, and cannot be aimed at an eye: an
            // aegis met face on turns the stock away as surely as it turns a shot away.
            if self.deflected(ctx, index, eye, false) {
                self.deflect(ctx, point);
                self.hit_marker = 0.12;
                return;
            }
            self.damage_machine(ctx, index, MELEE_DAMAGE, point, Hit::Melee);
            self.hit_marker = 0.12;
            self.shake = self.shake.max(0.5);
            return;
        }
        // Nothing hostile: what the level wants broken can be broken by hand as well.
        let broken = (0..self.target_health.len())
            .filter(|index| self.target_health[*index] > 0.0)
            .filter_map(|index| {
                let centre = ctx.transform_of(self.handles.targets[index])?.translation;
                let gap = centre - eye;
                let distance = gap.length();
                (distance < MELEE_RANGE + 0.6 && gap.normalize_or_zero().dot(view) > MELEE_CONE)
                    .then_some((index, centre, distance))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((index, centre, _)) = broken {
            self.damage_target(ctx, index, MELEE_DAMAGE, centre - view * 0.4);
            self.hit_marker = 0.12;
            self.shake = self.shake.max(0.5);
            return;
        }
        // Nothing to hurt: whatever loose thing is in front gets a shove.
        let mask = LayerMask(self.shot_mask);
        if let Some(hit) = ctx.raycast_layers(eye, view, MELEE_RANGE, None, mask) {
            let shove = match self.targets.get(&hit.entity) {
                Some(Target::Crate) => 90.0,
                Some(Target::Barrel(_)) => 210.0,
                _ => 0.0,
            };
            if shove > 0.0 {
                let push = (view + Vec3::Y * 0.25).normalize_or_zero() * shove;
                ctx.apply_impulse_at_point(hit.entity, push, hit.point);
            }
            self.spark(ctx, hit.point + hit.normal * 0.03, 5);
            self.sound_at(ctx, "hit", 0.6, hit.point);
        }
    }

    /// One of the level's targets, taking a hit. False if there is nothing left of it: a
    /// destroyed target is parked, and a shot that finds it should not be scored twice.
    pub(crate) fn damage_target(
        &mut self,
        ctx: &mut Context<'_>,
        index: usize,
        amount: f32,
        at: Vec3,
    ) -> bool {
        if self
            .target_health
            .get(index)
            .is_none_or(|left| *left <= 0.0)
        {
            return false;
        }
        self.target_health[index] -= amount;
        self.focus = Some(Target::Objective(index));
        self.focus_timer = 2.5;
        self.spark(ctx, at, 12);
        if self.target_health[index] > 0.0 {
            self.sound_at(ctx, "hit", 0.5, at);
            return true;
        }
        self.target_health[index] = 0.0;
        let centre = ctx
            .transform_of(self.handles.targets[index])
            .map_or(at, |t| t.translation);
        self.place_targets(ctx);
        self.progress[self.sector] += 1;
        self.kill_marker = 0.25;
        self.score_kill(ctx, TARGET_SCORE, false);
        self.boom(ctx, centre, 70);
        self.sound_at(ctx, "kill", 0.9, centre);
        true
    }

    fn damage_node(&mut self, ctx: &mut Context<'_>, index: usize, amount: f32, at: Vec3) {
        if self.warden_phase != 1 || self.node_health[index] <= 0.0 {
            return;
        }
        self.node_health[index] -= amount;
        self.spark(ctx, at, 10);
        self.focus = Some(Target::Node(index));
        self.focus_timer = 2.5;
        if self.node_health[index] > 0.0 {
            self.sound_at(ctx, "hit", 0.5, at);
            return;
        }
        self.node_health[index] = 0.0;
        self.score_kill(ctx, 250, false);
        self.kill_marker = 0.25;
        self.boom(ctx, at, 50);
        self.sound_at(ctx, "kill", 0.9, at);
        if self.node_health.iter().all(|h| *h <= 0.0) {
            self.warden_phase = 2;
            self.warden_timer = WARDEN_EXPOSED;
            self.sound(ctx, "shield", 0.9);
            // An Overmind is heard opening and heard shutting: its phases are the fight.
            if self.overmind() {
                self.end_beam(ctx);
                self.sound(ctx, "boss_roar", 0.9);
            }
            self.announce("CORE EXPOSED", "Its shell is open. Hit it while you can.");
        }
    }

    /// True if the shot hurt it: the shell turns everything away while a node lives.
    fn damage_warden(&mut self, ctx: &mut Context<'_>, amount: f32, at: Vec3) -> bool {
        if self.warden_phase != 2 {
            self.spark(ctx, at, 4);
            if self.warden_phase == 1 {
                self.say("The shell deflects it - destroy the nodes");
            }
            return false;
        }
        self.warden_health -= amount;
        self.focus = None;
        self.spark(ctx, at, 12);
        self.sound_at(ctx, "hit", 0.6, at);
        if self.warden_health <= 0.0 {
            self.warden_health = 0.0;
            self.warden_phase = 3;
            self.kills += 1;
            self.score += WARDEN_SCORE;
            self.kill_marker = 0.4;
            let centre = self.core();
            let lair = self.boss_sector();
            for offset in [Vec3::ZERO, Vec3::X * 1.5, Vec3::NEG_X * 1.5, Vec3::Y * 1.2] {
                self.boom(ctx, centre + offset, 60);
            }
            self.sound(ctx, "boom", 1.0);
            self.sound(ctx, "win", 0.6);
            // Whatever it had called up dies with it.
            for index in 0..self.machines.len() {
                if self.machines[index].alive && self.machines[index].sector == lair {
                    self.damage_machine(ctx, index, 10_000.0, centre, Hit::Own);
                }
            }
            self.shake = 2.5;
            for bolt in &mut self.bolts {
                bolt.life = 0.0;
            }
            self.end_beam(ctx);
            self.place_warden(ctx, 0.0);
            let name = self.boss_name().to_uppercase();
            self.announce(format!("{name} DESTROYED"), "The way out is open.");
        }
        true
    }

    /// Standing in something that burns: the same shield and the same health, and none of the
    /// noise a hit makes. There is no direction to be told about - it is underfoot - and a
    /// grunt every frame would be unbearable.
    pub(crate) fn burn_player(&mut self, ctx: &mut Context<'_>, amount: f32) {
        if self.health <= 0.0 || self.dev {
            return;
        }
        let amount = amount * self.settings.damage_scale();
        self.since_hit = 0.0;
        let absorbed = amount.min(self.shield);
        if absorbed > 0.0 && self.shield - absorbed <= 0.0 {
            self.sound(ctx, "shield", 0.7);
            self.shield_flash = 0.5;
        }
        self.shield -= absorbed;
        let through = amount - absorbed;
        if through > 0.0 {
            self.health -= through;
            self.hurt = self.hurt.max(0.35);
        } else {
            self.shield_flash = self.shield_flash.max(0.2);
        }
    }

    pub(crate) fn hurt_player(&mut self, ctx: &mut Context<'_>, amount: f32, from: Vec3) {
        if self.health <= 0.0 || self.dev {
            return;
        }
        let amount = amount * self.settings.damage_scale();
        self.since_hit = 0.0;
        let absorbed = amount.min(self.shield);
        if absorbed > 0.0 && self.shield - absorbed <= 0.0 {
            self.sound(ctx, "shield", 0.7);
            self.shield_flash = 0.5;
        }
        self.shield -= absorbed;
        let through = amount - absorbed;
        if through > 0.0 {
            self.health -= through;
            self.hurt = 0.6;
            self.sound(ctx, "hurt", 0.7);
        } else {
            self.shield_flash = self.shield_flash.max(0.2);
        }
        self.shake = self.shake.max((amount / 25.0).clamp(0.15, 1.0));
        // Kept as a bearing in the ship, not in the view: the HUD turns it as the player turns,
        // so the mark goes on pointing at whatever did it.
        let to = from - ctx.transform().translation;
        self.damage_from.push((to.x.atan2(-to.z), 1.4));
        if self.damage_from.len() > 6 {
            self.damage_from.remove(0);
        }
    }

    fn boom(&mut self, ctx: &mut Context<'_>, at: Vec3, particles: u32) {
        let index = self.next_boom;
        self.next_boom = (index + 1) % self.handles.booms.len();
        let emitter = self.handles.booms[index];
        ctx.set_transform_of(emitter, &flat(at.x, at.y, at.z));
        ctx.burst_particles(emitter, particles);
        let light = index % self.handles.boom_lights.len();
        ctx.set_transform_of(
            self.handles.boom_lights[light],
            &flat(at.x, at.y + 0.3, at.z),
        );
        self.boom_timers[light] = 0.14;
    }

    /// A blast: hurts everything near it, the player included, and throws the crates about.
    pub(crate) fn explode(&mut self, ctx: &mut Context<'_>, at: Vec3, radius: f32, damage: f32) {
        self.boom(ctx, at, 110);
        self.sound_at(ctx, "boom", 1.0, at);
        let falloff = |distance: f32| (1.0 - distance / radius).clamp(0.0, 1.0);
        for index in 0..self.machines.len() {
            if !self.machines[index].alive {
                continue;
            }
            let Some(centre) = ctx.transform_of(self.machines[index].root) else {
                continue;
            };
            let distance = centre.translation.distance(at);
            if distance < radius {
                // Machines take it harder than the player does: their own bombs are a weapon.
                self.damage_machine(
                    ctx,
                    index,
                    damage * 2.0 * falloff(distance),
                    centre.translation,
                    Hit::Blast,
                );
            }
        }
        for index in 0..self.target_health.len() {
            if self.target_health[index] <= 0.0 {
                continue;
            }
            let Some(centre) = ctx.transform_of(self.handles.targets[index]) else {
                continue;
            };
            let distance = centre.translation.distance(at);
            if distance < radius {
                self.damage_target(
                    ctx,
                    index,
                    damage * 2.0 * falloff(distance),
                    centre.translation,
                );
            }
        }
        for index in 0..self.handles.barrels.len() {
            if self.burst & (1 << index) != 0 || self.barrel_fuses[index] > 0.0 {
                continue;
            }
            if let Some(barrel) = ctx.transform_of(self.handles.barrels[index])
                && barrel.translation.distance(at) < radius
            {
                self.barrel_fuses[index] = 0.18;
            }
        }
        for crate_ in self.handles.crates.clone() {
            if let Some(transform) = ctx.transform_of(crate_) {
                let away = transform.translation - at;
                let distance = away.length();
                if distance < radius * 1.4 {
                    let push = (away.normalize_or_zero() + Vec3::Y * 0.6)
                        * 140.0
                        * falloff(distance / 1.4);
                    ctx.apply_impulse(crate_, push);
                }
            }
        }
        let player = ctx.transform().translation;
        let distance = player.distance(at);
        // Felt from further off than it hurts from.
        self.shake = self
            .shake
            .max(2.2 * (1.0 - distance / (radius * 3.0)).clamp(0.0, 1.0));
        if distance < radius {
            self.hurt_player(ctx, damage * falloff(distance), at);
        }
    }

    // ----- Machines ------------------------------------------------------------------------

    pub(crate) fn park_machine(&mut self, ctx: &mut Context<'_>, index: usize) {
        let machine = &mut self.machines[index];
        machine.alive = false;
        machine.awake = false;
        machine.health = 0.0;
        machine.fuse = 0.0;
        machine.windup = 0.0;
        machine.flinch = 0.0;
        machine.cloaked = false;
        machine.retreat = 0.0;
        let (root, body, body_rest, sight) =
            (machine.root, machine.body, machine.body_rest, machine.sight);
        let slot = index as f32 * 2.0;
        ctx.set_transform_of(root, &flat(slot, PARK_Y, 0.0));
        // Whatever the kind was doing with its own parts, it is not doing it now: the pool
        // hands this machine out again, and it should come back whole and unlit.
        ctx.set_local_transform_of(body, &body_rest);
        ctx.set_local_transform_of(sight, &flat(0.0, PARK_Y, 0.0));
    }

    /// The height of the ground under a point in a sector: the deck's own, or, out of doors,
    /// whatever the terrain is doing there, with the spawn's height as the fallback.
    pub(crate) fn ground_at(&self, ctx: &Context<'_>, sector: usize, at: Vec3) -> f32 {
        if self.level().sectors[sector].outdoor {
            ctx.terrain_height_at(at.x, at.z).unwrap_or(at.y)
        } else {
            at.y
        }
    }

    /// Puts a machine of `kind` into play at a place on the ground, if the pool has one free.
    pub(crate) fn spawn_machine(
        &mut self,
        ctx: &mut Context<'_>,
        sector: usize,
        kind: usize,
        at: Vec3,
    ) {
        let Some(index) = self
            .machines
            .iter()
            .position(|m| m.kind == kind && !m.alive)
        else {
            return;
        };
        let ground = self.ground_at(ctx, sector, at);
        let home = Vec3::new(at.x, ground + MACHINES[kind].height, at.z);
        let machine = &mut self.machines[index];
        machine.alive = true;
        machine.awake = false;
        machine.sector = sector;
        machine.health = MACHINES[kind].health;
        machine.home = home;
        machine.ground = ground;
        machine.cooldown = 0.8 + (index as f32 * 0.37) % 1.2;
        machine.burst_left = 0;
        machine.side = if index % 2 == 0 { 1.0 } else { -1.0 };
        machine.side_timer = 1.5 + (index as f32 * 0.53) % 2.0;
        machine.fuse = 0.0;
        machine.windup = 0.0;
        machine.flinch = 0.0;
        machine.recent = 0.0;
        machine.steady = 0.0;
        machine.aim = Vec3::ZERO;
        machine.unseen = 0.0;
        machine.retreat = 0.0;
        // A stalker arrives hidden. Everything else arrives as it is.
        machine.cloaked = kind == STALKER;
        // Whatever the eye was last drawn as, it is drawn afresh.
        machine.swell = -1.0;
        machine.yaw = std::f32::consts::PI;
        machine.pitch = 0.0;
        machine.phase = index as f32 * 1.7;
        ctx.set_transform_of(
            machine.root,
            &Transform {
                rotation: Quat::from_rotation_y(machine.yaw),
                ..flat(home.x, home.y, home.z)
            },
        );
    }

    /// Puts every machine's own parts back as the scene has them. A save keeps where everything
    /// is, and an eye caught mid-swell would be what the loaded game took for its resting size;
    /// the same goes for a body a stalker had hidden and a sight a lancer had drawn out.
    pub(crate) fn rest_eyes(&mut self, ctx: &mut Context<'_>) {
        for machine in &mut self.machines {
            ctx.set_local_transform_of(machine.eye, &machine.eye_rest);
            ctx.set_local_transform_of(machine.body, &machine.body_rest);
            ctx.set_local_transform_of(machine.sight, &flat(0.0, PARK_Y, 0.0));
            machine.swell = -1.0;
        }
    }

    pub(crate) fn machines_left(&self, sector: usize) -> usize {
        self.machines
            .iter()
            .filter(|m| m.alive && m.sector == sector)
            .count()
    }

    pub(crate) fn sees(&self, ctx: &Context<'_>, from: Vec3, to: Vec3) -> bool {
        let gap = to - from;
        let distance = gap.length();
        distance < 0.01
            || ctx
                .raycast_layers(
                    from,
                    gap / distance,
                    distance,
                    None,
                    LayerMask(self.world_mask),
                )
                .is_none()
    }

    pub(crate) fn launch(
        &mut self,
        ctx: &mut Context<'_>,
        from: Vec3,
        direction: Vec3,
        speed: f32,
        damage: f32,
    ) {
        let Some(bolt) = self.bolts.iter_mut().find(|b| !b.active) else {
            return;
        };
        bolt.active = true;
        bolt.at = from;
        bolt.velocity = direction.normalize_or_zero() * speed;
        bolt.damage = damage;
        bolt.life = 6.0;
        let entity = bolt.entity;
        ctx.set_transform_of(entity, &moved(ctx, entity, from));
    }

    /// Moves `step` along the deck unless the ship is in the way, staying inside the sector.
    /// Returns whether it moved.
    pub(crate) fn advance(
        &self,
        ctx: &Context<'_>,
        at: &mut Vec3,
        step: Vec3,
        sector: usize,
        reach: f32,
    ) -> bool {
        let length = step.length();
        if length < 1e-5 {
            return false;
        }
        let direction = step / length;
        let probe = Vec3::new(at.x, at.y.max(0.5), at.z);
        let mask = LayerMask(self.world_mask);
        if ctx
            .raycast_layers(probe, direction, length + reach, None, mask)
            .is_some()
        {
            return false;
        }
        let bounds = &self.level().sectors[sector];
        let next = *at + step;
        let margin = reach + 0.2;
        if next.x < bounds.lo[0] + margin
            || next.x > bounds.hi[0] - margin
            || next.z < bounds.lo[2] + margin
            || next.z > bounds.hi[2] - margin
        {
            return false;
        }
        *at = next;
        true
    }

    /// What pushes a machine away from the others near it, so that they spread out instead of
    /// flying and crawling inside one another.
    fn apart(places: &[(usize, Vec3)], index: usize, at: Vec3) -> Vec3 {
        let mut push = Vec3::ZERO;
        for (other, place) in places {
            let gap = horizontal(at - *place);
            let distance = gap.length();
            if *other != index && distance < SEPARATION && distance > 1e-3 {
                push += gap / distance * (1.0 - distance / SEPARATION);
            }
        }
        push
    }

    /// Draws a machine's eye as swollen as it should be. A swelling eye is the warning that a
    /// shot is coming, and the moment to be somewhere else.
    fn swell_eye(ctx: &mut Context<'_>, m: &mut Machine, swell: f32) {
        if (swell - m.swell).abs() < 0.02 && (swell > 0.0 || m.swell == 0.0) {
            return;
        }
        m.swell = swell;
        let mut drawn = m.eye_rest;
        drawn.scale = m.eye_rest.scale * (1.0 + swell * 1.3);
        ctx.set_local_transform_of(m.eye, &drawn);
    }

    pub(crate) fn run_machines(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;
        let chest = player + Vec3::new(0.0, 0.35, 0.0);
        let inside = self.inside_sector(ctx, self.sector);
        let grace = if self.sector == 0 { 2.5 } else { 0.4 };
        // Harder is faster as well as harder-hitting, and leads a moving target.
        let pace = DIFFICULTY_PACE[self.settings.difficulty];
        let lead = DIFFICULTY_LEAD[self.settings.difficulty];
        // A swarm of mites is one voice: whatever is left of the wait before it may be heard
        // biting again runs down here, once, rather than in each of the ten of them.
        self.mite_voice = (self.mite_voice - dt).max(0.0);
        let places: Vec<(usize, Vec3)> = (0..self.machines.len())
            .filter(|index| self.machines[*index].alive)
            .filter_map(|index| {
                let at = ctx.transform_of(self.machines[index].root)?.translation;
                Some((index, at))
            })
            .collect();

        for index in 0..self.machines.len() {
            if !self.machines[index].alive {
                continue;
            }
            let mut m = self.machines[index].clone();
            let Some(transform) = ctx.transform_of(m.root) else {
                continue;
            };
            let mut at = transform.translation;
            let to_player = chest - at;
            let distance = to_player.length();
            if !m.awake {
                m.awake = inside && self.sector_time > grace && m.sector == self.sector;
                self.machines[index] = m;
                continue;
            }
            let sight = self.sees(ctx, at, chest);
            let stats = &MACHINES[m.kind];
            // Out of doors the ground moves under it as it goes; inside, this is what it was.
            m.ground = self.ground_at(ctx, m.sector, Vec3::new(at.x, m.ground, at.z));
            let flat_to = horizontal(to_player).normalize_or_zero();
            let apart = Self::apart(&places, index, at);
            m.cooldown -= dt;
            m.side_timer -= dt;
            m.flinch = (m.flinch - dt).max(0.0);
            m.steady = (m.steady - dt).max(0.0);
            m.recent = (m.recent - stats.health * STAGGER_DRAIN * dt).max(0.0);
            if m.side_timer <= 0.0 {
                m.side = -m.side;
                m.side_timer = 1.6 + ctx.random_range(0.0, 2.2);
            }
            // A hit makes it twitch.
            let twitch = Quat::from_rotation_z((m.flinch * 45.0).sin() * m.flinch * 1.6);
            let rotation;
            let swell;

            match m.kind {
                SCOUT => {
                    // Holds a middle distance and circles, so it is never a still target.
                    let range = horizontal(to_player).length();
                    let radial = if range > 13.0 {
                        1.0
                    } else if range < 8.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    let tangent = Vec3::new(-flat_to.z, 0.0, flat_to.x) * m.side;
                    let step = (flat_to * radial + tangent * 0.8 + apart * 1.5).normalize_or_zero()
                        * stats.speed
                        * dt;
                    if !self.advance(ctx, &mut at, step, m.sector, 0.7) {
                        m.side = -m.side;
                        m.side_timer = 1.2;
                    }
                    m.phase += dt;
                    let ceiling = self.level().sectors[m.sector].hi[1] - 0.9;
                    at.y = (m.ground + stats.height + (m.phase * 1.7).sin() * 0.35).min(ceiling);
                    rotation = facing(to_player) * twitch;
                    // It never fires the moment it sees the player: the eye swells first.
                    let engaged = sight && distance < 32.0;
                    if !engaged {
                        m.cooldown = m.cooldown.max(WINDUP);
                    }
                    swell = 1.0 - (m.cooldown / WINDUP).clamp(0.0, 1.0);
                    if engaged && m.cooldown <= 0.0 {
                        m.cooldown = (stats.interval + ctx.random_range(0.0, 0.6)) / pace;
                        let speed = stats.bolt_speed * pace;
                        let aim = chest
                            + horizontal(self.velocity) * (distance / speed * lead)
                            + Vec3::new(
                                ctx.random_range(-0.35, 0.35),
                                ctx.random_range(-0.25, 0.25),
                                0.0,
                            );
                        let direction = (aim - at).normalize_or_zero();
                        self.launch(ctx, at + direction * 0.75, direction, speed, stats.damage);
                        self.sound_at(ctx, "bolt", 0.5, at);
                    }
                }
                TURRET => {
                    // The head turns at a fixed rate, and only fires once it has turned far enough.
                    let wanted = (-flat_to.x).atan2(-flat_to.z);
                    let error = wrap(wanted - m.yaw);
                    let turn = 2.2 * pace * dt;
                    m.yaw = wrap(m.yaw + error.clamp(-turn, turn));
                    m.pitch = (to_player.y / distance.max(0.1)).clamp(-0.6, 0.6).asin();
                    let head = Quat::from_rotation_y(m.yaw) * Quat::from_rotation_x(m.pitch);
                    ctx.set_local_transform_of(
                        m.head,
                        &Transform {
                            rotation: head * twitch,
                            ..flat(0.0, HEAD_HEIGHT, 0.0)
                        },
                    );
                    rotation = Quat::IDENTITY;
                    let aimed = error.abs() < 0.14 && sight && distance < 40.0;
                    if m.burst_left > 0 {
                        if m.cooldown <= 0.0 {
                            m.burst_left -= 1;
                            m.cooldown = if m.burst_left == 0 {
                                stats.interval / pace
                            } else {
                                0.13
                            };
                            let muzzle = at + Vec3::new(0.0, HEAD_HEIGHT, 0.0);
                            let direction = head * Vec3::NEG_Z;
                            self.launch(
                                ctx,
                                muzzle + direction * 1.1,
                                direction,
                                stats.bolt_speed * pace,
                                stats.damage,
                            );
                            self.sound_at(ctx, "bolt", 0.55, at);
                        }
                    } else if m.windup > 0.0 {
                        // Committed: it fires where it is pointing when the warning runs out.
                        m.windup -= dt;
                        if m.windup <= 0.0 {
                            m.windup = 0.0;
                            m.burst_left = 3;
                        }
                    } else if aimed && m.cooldown <= 0.0 {
                        m.windup = WINDUP;
                    }
                    swell = if m.burst_left > 0 {
                        1.0
                    } else if m.windup > 0.0 {
                        1.0 - m.windup / WINDUP
                    } else {
                        0.0
                    };
                }
                CRAWLER => {
                    if m.fuse > 0.0 {
                        m.fuse -= dt;
                        if m.fuse <= 0.0 {
                            self.machines[index] = m;
                            self.damage_machine(ctx, index, 10_000.0, at, Hit::Own);
                            continue;
                        }
                    } else if horizontal(to_player).length() < CRAWLER_TRIGGER && sight {
                        m.fuse = CRAWLER_FUSE;
                        self.sound_at(ctx, "beep", 0.9, at);
                    } else {
                        let step = (flat_to + apart).normalize_or_zero() * stats.speed * dt;
                        if !self.advance(ctx, &mut at, step, m.sector, 0.6) {
                            // Blocked: slide along whatever it is, one way for a while.
                            let slide =
                                Vec3::new(-flat_to.z, 0.0, flat_to.x) * m.side * stats.speed * dt;
                            if !self.advance(ctx, &mut at, slide, m.sector, 0.6) {
                                m.side = -m.side;
                            }
                        }
                        m.phase += dt * 9.0;
                        at.y = m.ground + stats.height + m.phase.sin().abs() * 0.06;
                    }
                    m.yaw = (-flat_to.x).atan2(-flat_to.z);
                    // Lit, it shakes, and its charge swells.
                    let shake = if m.fuse > 0.0 {
                        (m.fuse * 60.0).sin() * 0.08
                    } else {
                        0.0
                    };
                    rotation = Quat::from_rotation_y(m.yaw + shake) * twitch;
                    swell = if m.fuse > 0.0 {
                        1.0 - m.fuse / CRAWLER_FUSE
                    } else {
                        0.0
                    };
                }
                BULWARK => {
                    // Walks the player down and fires a fan of bolts.
                    if horizontal(to_player).length() > 9.0 {
                        let step = (flat_to + apart).normalize_or_zero() * stats.speed * dt;
                        if !self.advance(ctx, &mut at, step, m.sector, 0.9) {
                            let slide =
                                Vec3::new(-flat_to.z, 0.0, flat_to.x) * m.side * stats.speed * dt;
                            self.advance(ctx, &mut at, slide, m.sector, 0.9);
                        }
                        m.phase += dt * 4.0;
                    }
                    at.y = m.ground + stats.height + m.phase.sin().abs() * 0.05;
                    m.yaw = (-flat_to.x).atan2(-flat_to.z);
                    rotation = Quat::from_rotation_y(m.yaw) * twitch;
                    let engaged = sight && distance < 34.0;
                    if !engaged {
                        m.cooldown = m.cooldown.max(WINDUP);
                    }
                    swell = 1.0 - (m.cooldown / WINDUP).clamp(0.0, 1.0);
                    if engaged && m.cooldown <= 0.0 {
                        m.cooldown = stats.interval / pace;
                        let muzzle = at + Vec3::new(0.0, 0.3, 0.0);
                        for fan in -2..=2 {
                            let direction = Quat::from_rotation_y(fan as f32 * 0.11)
                                * to_player.normalize_or_zero();
                            self.launch(
                                ctx,
                                muzzle + direction * 1.3,
                                direction,
                                stats.bolt_speed * pace,
                                stats.damage,
                            );
                        }
                        self.sound_at(ctx, "bolt", 0.8, at);
                    }
                }
                // The kinds the later missions bring, each with a fight of its own: the five of
                // them are `machines.rs`.
                MITE | LANCER | BOMBARD | STALKER | AEGIS => {
                    let sense = Sense {
                        to_player,
                        flat_to,
                        apart,
                        distance,
                        sight,
                        pace,
                        lead,
                        dt,
                    };
                    let (turned, glow) = match m.kind {
                        MITE => self.run_mite(ctx, &mut m, &mut at, &sense),
                        LANCER => self.run_lancer(ctx, &mut m, &mut at, &sense),
                        BOMBARD => self.run_bombard(ctx, &mut m, &mut at, &sense),
                        STALKER => self.run_stalker(ctx, &mut m, &mut at, &sense),
                        _ => self.run_aegis(ctx, &mut m, &mut at, &sense),
                    };
                    rotation = turned * twitch;
                    swell = glow;
                }
                // A kind is a number rather than an enum, because the pool is a row of counts:
                // one more of them in the table, and it stands there until it is given a fight.
                _ => {
                    rotation = transform.rotation;
                    swell = 0.0;
                }
            }

            Self::swell_eye(ctx, &mut m, swell);
            ctx.set_transform_of(
                m.root,
                &Transform {
                    translation: at,
                    rotation,
                    scale: transform.scale,
                },
            );
            self.machines[index] = m;
        }
    }

    // ----- The boss ----------------------------------------------------------------------------

    /// Where the level's boss sits, and which sector it sits in. A level with no boss has
    /// neither, and nothing ever asks twice.
    pub(crate) fn core(&self) -> Vec3 {
        self.level()
            .boss
            .as_ref()
            .map_or(Vec3::new(0.0, PARK_Y, 0.0), |boss| Vec3::from(boss.core))
    }

    pub(crate) fn boss_sector(&self) -> usize {
        self.level()
            .boss
            .as_ref()
            .map_or(usize::MAX, |boss| boss.sector)
    }

    /// What it started with, which is what its bar is drawn against.
    pub(crate) fn boss_health(&self) -> f32 {
        self.level()
            .boss
            .as_ref()
            .map_or(1.0, |boss| boss.health.max(1.0))
    }

    /// Places the core's shell and its nodes for the phase it is in. A level with no boss
    /// leaves them where its scene parked them, far below the deck.
    pub(crate) fn place_warden(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if self.level().boss.is_none() {
            return;
        }
        self.warden_spin += dt;
        let core = self.core();
        let dead = self.warden_phase == 3;
        let hover = if dead {
            PARK_Y
        } else {
            core.y + (self.warden_spin * 0.8).sin() * 0.25
        };
        ctx.set_transform_of(
            self.handles.warden,
            &Transform {
                rotation: Quat::from_rotation_y(self.warden_spin * 0.4),
                ..flat(core.x, hover, core.z)
            },
        );
        // The shell is a child: open, it is dropped out of sight.
        let shell_y = if self.warden_phase == 2 { -200.0 } else { 0.0 };
        ctx.set_local_transform_of(
            self.handles.warden_shell,
            &Transform {
                scale: Vec3::splat(3.4),
                ..flat(0.0, shell_y, 0.0)
            },
        );
        for (index, node) in self.handles.nodes.into_iter().enumerate() {
            let up = self.warden_phase == 1 && self.node_health[index] > 0.0;
            let angle = self.warden_spin * 0.9 + index as f32 * std::f32::consts::FRAC_PI_2;
            let at = if up {
                Vec3::new(
                    core.x + angle.cos() * NODE_ORBIT,
                    core.y + (angle * 2.0).sin() * 1.2,
                    core.z + angle.sin() * NODE_ORBIT,
                )
            } else {
                Vec3::new(core.x + index as f32 * 2.0, PARK_Y, core.z)
            };
            ctx.set_transform_of(
                node,
                &Transform {
                    rotation: Quat::from_rotation_y(angle * 1.5),
                    ..flat(at.x, at.y, at.z)
                },
            );
        }
    }

    fn raise_nodes(&mut self, ctx: &mut Context<'_>) {
        self.warden_phase = 1;
        self.node_health = [NODE_HEALTH; 4];
        self.warden_attack = 2.5;
        self.warden_ring = 6.0;
        self.warden_echo = 0.0;
        self.warden_warned = false;
        // A shell that has just shut has a sweep to wind up to, like everything else it does.
        self.beam_timer = BEAM_INTERVAL;
        self.beam_charge = 0.0;
        self.sound(ctx, "warden", 0.9);
    }

    /// A ring of bolts at chest height: jump it, or be behind cover. The Overmind's rings are
    /// denser, and leave less of a gap to stand in.
    fn launch_ring(&mut self, ctx: &mut Context<'_>, offset: f32) {
        let core = self.core();
        let count = if self.overmind() { 18 } else { 14 };
        for k in 0..count {
            let angle =
                (k as f32 + offset) / count as f32 * std::f32::consts::TAU + self.warden_spin;
            let direction = Vec3::new(angle.cos(), 0.0, angle.sin());
            let from = Vec3::new(core.x, 1.0, core.z) + direction * 2.4;
            self.launch(ctx, from, direction, 9.0, 12.0);
        }
        self.sound_at(ctx, "bolt", 1.0, core);
    }

    /// Whether the level's boss is the Overmind rather than the Warden. The two are built the
    /// same way - nodes hold a shell shut, the core is only open for a while, it calls for help
    /// on every cycle - and what the Overmind has on top of that is in `machines.rs`: a beam it
    /// sweeps its floor with, a worse class of guard, and a last phase with no restraint in it.
    pub(crate) fn overmind(&self) -> bool {
        self.level()
            .boss
            .as_ref()
            .is_some_and(|boss| boss.kind == 1)
    }

    pub(crate) fn run_warden(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if self.level().boss.is_none() || self.warden_phase == 3 {
            return;
        }
        self.place_warden(ctx, dt);
        let player = ctx.transform().translation;
        let lair = self.boss_sector();
        if self.warden_phase == 0 {
            // It wakes when someone walks into its room.
            if self.sector == lair && self.inside_sector(ctx, lair) {
                self.raise_nodes(ctx);
                let name = self.boss_name().to_uppercase();
                self.announce(
                    format!("THE {name}"),
                    "Four nodes hold its shell shut. Break them.",
                );
            }
            return;
        }
        if self.warden_phase == 2 {
            self.warden_timer -= dt;
            if self.warden_timer <= 0.0 {
                // The shell closes, the nodes come back, and it calls for help: more of it each
                // time, so that a fight left to drag on gets harder rather than staying put.
                let core = self.core();
                self.warden_cycles += 1;
                self.raise_nodes(ctx);
                if self.overmind() {
                    self.sound(ctx, "boss_roar", 0.9);
                    self.summon_guard(ctx, lair, core);
                } else {
                    let ground = self.level().sectors[lair].lo[1];
                    let guard = |x: f32, z: f32| Vec3::new(x, ground, core.z + z);
                    self.spawn_machine(ctx, lair, SCOUT, guard(core.x - 10.0, 6.0));
                    self.spawn_machine(ctx, lair, SCOUT, guard(core.x + 10.0, -6.0));
                    if self.warden_cycles >= 2 {
                        self.spawn_machine(ctx, lair, CRAWLER, guard(core.x - 13.0, 0.0));
                        self.spawn_machine(ctx, lair, CRAWLER, guard(core.x + 13.0, 0.0));
                    }
                    if self.warden_cycles >= 3 {
                        self.spawn_machine(ctx, lair, SCOUT, guard(core.x, 12.0));
                    }
                }
                self.say("The shell has closed - it is calling for help");
            }
        }

        let core = self.core();
        let chest = player + Vec3::new(0.0, 0.35, 0.0);
        self.warden_attack -= dt;
        self.warden_ring -= dt;
        // Angrier as it is worn down, and the Overmind angrier again once there is little
        // enough of it left that it has nothing to save itself for.
        self.check_rage(ctx, core);
        let mut rage = 1.0 + (1.0 - self.warden_health / self.boss_health()) * 0.8;
        if self.enraged {
            rage *= 1.35;
        }
        if self.warden_attack <= 0.0 && self.sees(ctx, core, chest) {
            self.warden_attack = 1.7 / rage;
            let aim = (chest - core).normalize_or_zero();
            // The Overmind throws six where the Warden throws three, across twice the spread.
            let fan: i32 = if self.overmind() { 3 } else { 1 };
            for step in -fan..=fan {
                if fan == 3 && step == 0 {
                    continue;
                }
                let direction = Quat::from_rotation_y(step as f32 * 0.09) * aim;
                self.launch(ctx, core + direction * 2.2, direction, 19.0, 9.0);
            }
            self.sound_at(ctx, "bolt", 0.9, core);
        }
        // The ring is warned of a second ahead, by the sound of it and in words.
        if self.warden_ring <= 1.0 && !self.warden_warned {
            self.warden_warned = true;
            self.sound_at(ctx, "warden", 0.8, core);
            let key = self.settings.key_name(Action::Jump);
            self.say(format!("Ring incoming - jump it [{key}]"));
        }
        if self.warden_ring <= 0.0 {
            self.warden_ring = 6.5 / rage;
            self.warden_warned = false;
            self.launch_ring(ctx, 0.0);
            // Worn down past half, it sends a second ring through the gaps in the first; and
            // an enraged Overmind sends it hard on the heels of the first, so that the two are
            // one wall rather than two things to jump.
            if rage > 1.4 {
                self.warden_echo = if self.enraged { 0.45 } else { 0.8 };
            }
        }
        if self.warden_echo > 0.0 {
            self.warden_echo -= dt;
            if self.warden_echo <= 0.0 {
                self.warden_echo = 0.0;
                self.launch_ring(ctx, 0.5);
            }
        }
        // Only the Overmind sweeps, and only while its shell is shut: an open core is already
        // all the fight the player has room for.
        if self.overmind() {
            self.run_beam(ctx, dt);
        }
    }

    // ----- Bolts and effects -----------------------------------------------------------------

    pub(crate) fn run_bolts(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;
        let mask = LayerMask(self.world_mask);
        for index in 0..self.bolts.len() {
            if !self.bolts[index].active {
                continue;
            }
            let bolt = self.bolts[index].clone();
            let step = bolt.velocity * dt;
            let length = step.length();
            let direction = step / length.max(1e-6);
            let mut done = bolt.life - dt <= 0.0;
            let mut struck = None;

            // The player is a capsule about the body's centre; the bolt a point swept along
            // its step. The nearest the step comes to the capsule's axis decides it.
            let along = ((player - bolt.at).dot(direction)).clamp(0.0, length);
            let nearest = bolt.at + direction * along;
            let offset = nearest - player;
            if horizontal(offset).length() < 0.5 && offset.y.abs() < 0.95 {
                struck = Some(nearest);
            }
            let wall = ctx.raycast_layers(bolt.at, direction, length, None, mask);
            if let Some(hit) = &wall
                && struck.is_none_or(|_| hit.distance < along)
            {
                struck = None;
                done = true;
                self.spark(ctx, hit.point + hit.normal * 0.05, 6);
            }
            if let Some(point) = struck {
                done = true;
                let from = point - direction * 2.0;
                self.hurt_player(ctx, bolt.damage, from);
            }

            let bolt = &mut self.bolts[index];
            if done {
                bolt.active = false;
                let slot = index as f32 * 0.5;
                ctx.set_transform_of(
                    bolt.entity,
                    &moved(ctx, bolt.entity, Vec3::new(slot, PARK_Y, 8.0)),
                );
            } else {
                bolt.at += step;
                bolt.life -= dt;
                let (entity, at) = (bolt.entity, bolt.at);
                ctx.set_transform_of(entity, &moved(ctx, entity, at));
            }
        }
    }

    pub(crate) fn run_effects(&mut self, ctx: &mut Context<'_>, dt: f32) {
        for index in 0..self.tracer_timers.len() {
            if self.tracer_timers[index] > 0.0 {
                self.tracer_timers[index] -= dt;
                if self.tracer_timers[index] <= 0.0 {
                    let tracer = self.handles.tracers[index];
                    ctx.set_transform_of(tracer, &moved(ctx, tracer, Vec3::new(0.0, PARK_Y, 4.0)));
                }
            }
        }
        for index in 0..self.boom_timers.len() {
            if self.boom_timers[index] > 0.0 {
                self.boom_timers[index] -= dt;
                if self.boom_timers[index] <= 0.0 {
                    ctx.set_transform_of(self.handles.boom_lights[index], &flat(0.0, PARK_Y, 0.0));
                }
            }
        }
        for index in 0..self.barrel_fuses.len() {
            if self.barrel_fuses[index] > 0.0 {
                self.barrel_fuses[index] -= dt;
                if self.barrel_fuses[index] <= 0.0 {
                    self.burst_barrel(ctx, index);
                }
            }
        }
        self.hurt = (self.hurt - dt).max(0.0);
        self.shield_flash = (self.shield_flash - dt).max(0.0);
        self.toast_timer = (self.toast_timer - dt).max(0.0);
        self.banner_timer = (self.banner_timer - dt).max(0.0);
        for entry in &mut self.damage_from {
            entry.1 -= dt;
        }
        self.damage_from.retain(|entry| entry.1 > 0.0);
    }

    fn burst_barrel(&mut self, ctx: &mut Context<'_>, index: usize) {
        if self.burst & (1 << index) != 0 {
            return;
        }
        self.burst |= 1 << index;
        let barrel = self.handles.barrels[index];
        let at = ctx
            .transform_of(barrel)
            .map_or(Vec3::ZERO, |t| t.translation);
        ctx.set_transform_of(barrel, &flat(index as f32 * 2.0, PARK_Y - 6.0, 20.0));
        ctx.set_velocity(barrel, Vec3::ZERO);
        self.score += 25;
        self.explode(ctx, at, BARREL_BLAST, BARREL_DAMAGE);
    }

    /// Everything that is only ever in flight: bolts, tracers, flashes. Put away on a reset and
    /// on a load, where the save caught them mid-air.
    pub(crate) fn park_transients(&mut self, ctx: &mut Context<'_>) {
        for (index, bolt) in self.bolts.iter_mut().enumerate() {
            bolt.active = false;
            let slot = index as f32 * 0.5;
            ctx.set_transform_of(
                bolt.entity,
                &moved(ctx, bolt.entity, Vec3::new(slot, PARK_Y, 8.0)),
            );
        }
        for (index, tracer) in self.handles.tracers.iter().enumerate() {
            ctx.set_transform_of(*tracer, &moved(ctx, *tracer, Vec3::new(0.0, PARK_Y, 4.0)));
            self.tracer_timers[index] = 0.0;
        }
        for (index, light) in self.handles.boom_lights.iter().enumerate() {
            ctx.set_transform_of(*light, &flat(0.0, PARK_Y, 0.0));
            self.boom_timers[index] = 0.0;
        }
        for index in 0..self.shells.len() {
            self.shells[index].active = false;
            self.park_shell(ctx, index);
        }
        self.barrel_fuses.iter_mut().for_each(|fuse| *fuse = 0.0);
        self.flash_timer = 0.0;
        for index in 0..self.drops.len() {
            self.drops[index].active = false;
            self.park_drop(ctx, index);
        }
    }
}
