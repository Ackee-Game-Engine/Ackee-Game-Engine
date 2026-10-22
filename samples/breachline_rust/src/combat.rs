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
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Machine {
    pub root: Entity,
    /// The part of a turret that turns; null for everything else.
    pub head: Entity,
    pub kind: usize,
    pub sector: usize,
    pub alive: bool,
    pub awake: bool,
    pub health: f32,
    pub home: Vec3,
    pub cooldown: f32,
    pub burst_left: u32,
    /// Which way a scout circles, and a crawler slides along a wall; and how long it has left.
    pub side: f32,
    pub side_timer: f32,
    /// A crawler's fuse: counting down once lit.
    pub fuse: f32,
    pub yaw: f32,
    pub phase: f32,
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

fn horizontal(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// The rotation that points an entity's -Z along `direction`.
fn facing(direction: Vec3) -> Quat {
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

        let trigger = if weapon.automatic {
            self.settings.down(ctx, Action::Fire)
        } else {
            self.settings.pressed(ctx, Action::Fire)
        };
        if !trigger || self.cooldown > 0.0 {
            return;
        }
        if self.mag[self.weapon] <= 0 {
            if can_reload {
                self.start_reload(ctx);
            } else if self.settings.pressed(ctx, Action::Fire) {
                self.sound(ctx, "empty", 0.6);
                self.say("Out of ammunition");
            }
            return;
        }

        self.mag[self.weapon] -= 1;
        self.cooldown = weapon.interval;
        self.shots += 1;
        self.flash_timer = 0.05;
        self.sound(ctx, weapon.sound, 0.55);
        let eye = self.eye(ctx);
        let view = self
            .dev_aim(ctx, eye)
            .unwrap_or_else(|| self.view_direction());
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let up = right.cross(view).normalize_or_zero();
        let muzzle = eye + view * 0.75 + right * 0.17 - up * 0.13;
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
            if weapon.pellets > 1 && hit.point.distance(eye) > 12.0 {
                damage *= 0.5;
            }
            let target = self.targets.get(&hit.entity).copied();
            match target {
                Some(Target::Machine(index)) => {
                    self.damage_machine(ctx, index, damage, hit.point);
                    landed = true;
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
                Some(Target::Machine(_) | Target::Node(_) | Target::Warden)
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
        let index = self.next_tracer;
        self.next_tracer = (index + 1) % self.handles.tracers.len();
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

    pub(crate) fn damage_machine(
        &mut self,
        ctx: &mut Context<'_>,
        index: usize,
        amount: f32,
        at: Vec3,
    ) {
        let machine = &mut self.machines[index];
        if !machine.alive {
            return;
        }
        machine.health -= amount;
        machine.awake = true;
        let dead = machine.health <= 0.0;
        let kind = machine.kind;
        self.spark(ctx, at, 10);
        if !dead {
            self.sound_at(ctx, "hit", 0.5, at);
            return;
        }
        let centre = ctx
            .transform_of(self.machines[index].root)
            .map_or(at, |t| t.translation);
        self.park_machine(ctx, index);
        self.kills += 1;
        ctx.unlock_achievement("first_kill");
        ctx.set_stat("kills", f64::from(self.kills));
        self.score += MACHINES[kind].score;
        self.kill_marker = 0.25;
        if kind == CRAWLER {
            // Its charge goes off whether it got to the player or not.
            self.explode(ctx, centre, CRAWLER_BLAST, MACHINES[CRAWLER].damage);
        } else {
            self.boom(ctx, centre, 40);
            self.sound_at(ctx, "kill", 0.8, centre);
        }
    }

    fn damage_node(&mut self, ctx: &mut Context<'_>, index: usize, amount: f32, at: Vec3) {
        if self.warden_phase != 1 || self.node_health[index] <= 0.0 {
            return;
        }
        self.node_health[index] -= amount;
        self.spark(ctx, at, 10);
        if self.node_health[index] > 0.0 {
            self.sound_at(ctx, "hit", 0.5, at);
            return;
        }
        self.node_health[index] = 0.0;
        self.score += 250;
        self.kill_marker = 0.25;
        self.boom(ctx, at, 50);
        self.sound_at(ctx, "kill", 0.9, at);
        if self.node_health.iter().all(|h| *h <= 0.0) {
            self.warden_phase = 2;
            self.warden_timer = WARDEN_EXPOSED;
            self.sound(ctx, "shield", 0.9);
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
        self.spark(ctx, at, 12);
        self.sound_at(ctx, "hit", 0.6, at);
        if self.warden_health <= 0.0 {
            self.warden_health = 0.0;
            self.warden_phase = 3;
            self.kills += 1;
            ctx.unlock_achievement("warden");
            ctx.set_stat("kills", f64::from(self.kills));
            self.score += WARDEN_SCORE;
            self.kill_marker = 0.4;
            let centre = Vec3::from(CORE);
            for offset in [Vec3::ZERO, Vec3::X * 1.5, Vec3::NEG_X * 1.5, Vec3::Y * 1.2] {
                self.boom(ctx, centre + offset, 60);
            }
            self.sound(ctx, "boom", 1.0);
            self.sound(ctx, "win", 0.6);
            // Whatever it had called up dies with it.
            for index in 0..self.machines.len() {
                if self.machines[index].alive && self.machines[index].sector == 4 {
                    self.damage_machine(ctx, index, 10_000.0, centre);
                }
            }
            for bolt in &mut self.bolts {
                bolt.life = 0.0;
            }
            self.place_warden(ctx, 0.0);
            self.announce("WARDEN DESTROYED", "The pod bay is open. Get off the ship.");
        }
        true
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
        let through = amount - absorbed;
        if through > 0.0 {
            self.hurt = 0.6;
            self.sound(ctx, "hurt", 0.7);
        } else {
            self.shield_flash = self.shield_flash.max(0.2);
        }
        // The hit is a gameplay effect (Phase 54b): what the shield takes and what gets through
        // are its magnitudes, handed over in the player's `incoming_shield` and
        // `incoming_health`, and it lands on the attributes at once.
        let me = ctx.entity();
        ctx.set_attribute_base(me, "incoming_shield", absorbed);
        ctx.set_attribute_base(me, "incoming_health", through);
        ctx.apply_effect(me, HIT_EFFECT, false);
        self.pull_vitals(ctx);
        let to = from - ctx.transform().translation;
        let bearing = to.x.atan2(-to.z);
        self.damage_from.push((wrap(bearing + self.yaw), 1.2));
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
        let slot = index as f32 * 2.0;
        ctx.set_transform_of(machine.root, &flat(slot, PARK_Y, 0.0));
    }

    /// Puts a machine of `kind` into play, if the pool has one free.
    pub(crate) fn spawn_machine(
        &mut self,
        ctx: &mut Context<'_>,
        sector: usize,
        kind: usize,
        x: f32,
        z: f32,
    ) {
        let Some(index) = self
            .machines
            .iter()
            .position(|m| m.kind == kind && !m.alive)
        else {
            return;
        };
        let home = Vec3::new(x, MACHINES[kind].height, z);
        let machine = &mut self.machines[index];
        machine.alive = true;
        machine.awake = false;
        machine.sector = sector;
        machine.health = MACHINES[kind].health;
        machine.home = home;
        machine.cooldown = 0.8 + (index as f32 * 0.37) % 1.2;
        machine.burst_left = 0;
        machine.side = if index % 2 == 0 { 1.0 } else { -1.0 };
        machine.side_timer = 1.5 + (index as f32 * 0.53) % 2.0;
        machine.fuse = 0.0;
        machine.yaw = std::f32::consts::PI;
        machine.phase = index as f32 * 1.7;
        ctx.set_transform_of(
            machine.root,
            &Transform {
                rotation: Quat::from_rotation_y(machine.yaw),
                ..flat(home.x, home.y, home.z)
            },
        );
    }

    pub(crate) fn machines_left(&self, sector: usize) -> usize {
        self.machines
            .iter()
            .filter(|m| m.alive && m.sector == sector)
            .count()
    }

    fn sees(&self, ctx: &Context<'_>, from: Vec3, to: Vec3) -> bool {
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

    fn launch(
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
    fn advance(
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
        let bounds = &SECTORS[sector];
        let next = *at + step;
        let margin = reach + 0.2;
        if next.x < bounds.x0 + margin
            || next.x > bounds.x1 - margin
            || next.z > bounds.z0 - margin
            || next.z < bounds.z1 + margin
        {
            return false;
        }
        *at = next;
        true
    }

    pub(crate) fn run_machines(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;
        let chest = player + Vec3::new(0.0, 0.35, 0.0);
        let bounds = &SECTORS[self.sector];
        let inside = player.z < bounds.z0 - 1.0 || self.sector == 0;
        let grace = if self.sector == 0 { 2.5 } else { 0.4 };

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
            let flat_to = horizontal(to_player).normalize_or_zero();
            m.cooldown -= dt;
            m.side_timer -= dt;
            if m.side_timer <= 0.0 {
                m.side = -m.side;
                m.side_timer = 1.6 + ctx.random_range(0.0, 2.2);
            }
            let rotation;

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
                    let step =
                        (flat_to * radial + tangent * 0.8).normalize_or_zero() * stats.speed * dt;
                    if !self.advance(ctx, &mut at, step, m.sector, 0.7) {
                        m.side = -m.side;
                        m.side_timer = 1.2;
                    }
                    m.phase += dt;
                    let ceiling = SECTORS[m.sector].height - 0.9;
                    at.y = (stats.height + (m.phase * 1.7).sin() * 0.35).min(ceiling);
                    rotation = facing(to_player);
                    if sight && m.cooldown <= 0.0 && distance < 32.0 {
                        m.cooldown = stats.interval + ctx.random_range(0.0, 0.6);
                        let aim = chest
                            + Vec3::new(
                                ctx.random_range(-0.35, 0.35),
                                ctx.random_range(-0.25, 0.25),
                                0.0,
                            );
                        let direction = (aim - at).normalize_or_zero();
                        self.launch(
                            ctx,
                            at + direction * 0.75,
                            direction,
                            stats.bolt_speed,
                            stats.damage,
                        );
                        self.sound_at(ctx, "bolt", 0.5, at);
                    }
                }
                TURRET => {
                    // The head turns at a fixed rate, and only fires once it has turned far enough.
                    let wanted = (-flat_to.x).atan2(-flat_to.z);
                    let error = wrap(wanted - m.yaw);
                    let turn = 2.2 * dt;
                    m.yaw = wrap(m.yaw + error.clamp(-turn, turn));
                    let pitch = (to_player.y / distance.max(0.1)).clamp(-0.6, 0.6).asin();
                    ctx.set_local_transform_of(
                        m.head,
                        &Transform {
                            rotation: Quat::from_rotation_y(m.yaw) * Quat::from_rotation_x(pitch),
                            ..flat(0.0, 0.3, 0.0)
                        },
                    );
                    rotation = Quat::IDENTITY;
                    let aimed = error.abs() < 0.14 && sight && distance < 40.0;
                    if m.burst_left > 0 && m.cooldown <= 0.0 {
                        m.burst_left -= 1;
                        m.cooldown = if m.burst_left == 0 {
                            stats.interval
                        } else {
                            0.13
                        };
                        let muzzle = at + Vec3::new(0.0, 0.3, 0.0);
                        let direction = Quat::from_rotation_y(m.yaw)
                            * Quat::from_rotation_x(pitch)
                            * Vec3::NEG_Z;
                        self.launch(
                            ctx,
                            muzzle + direction * 1.1,
                            direction,
                            stats.bolt_speed,
                            stats.damage,
                        );
                        self.sound_at(ctx, "bolt", 0.55, at);
                    } else if aimed && m.cooldown <= 0.0 {
                        m.burst_left = 3;
                    }
                }
                CRAWLER => {
                    if m.fuse > 0.0 {
                        m.fuse -= dt;
                        if m.fuse <= 0.0 {
                            self.machines[index] = m;
                            self.damage_machine(ctx, index, 10_000.0, at);
                            continue;
                        }
                    } else if horizontal(to_player).length() < CRAWLER_TRIGGER && sight {
                        m.fuse = CRAWLER_FUSE;
                        self.sound_at(ctx, "beep", 0.9, at);
                    } else {
                        let step = flat_to * stats.speed * dt;
                        if !self.advance(ctx, &mut at, step, m.sector, 0.6) {
                            // Blocked: slide along whatever it is, one way for a while.
                            let slide =
                                Vec3::new(-flat_to.z, 0.0, flat_to.x) * m.side * stats.speed * dt;
                            if !self.advance(ctx, &mut at, slide, m.sector, 0.6) {
                                m.side = -m.side;
                            }
                        }
                        m.phase += dt * 9.0;
                        at.y = stats.height + m.phase.sin().abs() * 0.06;
                    }
                    m.yaw = (-flat_to.x).atan2(-flat_to.z);
                    // Lit, it shakes.
                    let shake = if m.fuse > 0.0 {
                        (m.fuse * 60.0).sin() * 0.08
                    } else {
                        0.0
                    };
                    rotation = Quat::from_rotation_y(m.yaw + shake);
                }
                BULWARK => {
                    // Walks the player down and fires a fan of bolts.
                    if horizontal(to_player).length() > 9.0 {
                        let step = flat_to * stats.speed * dt;
                        if !self.advance(ctx, &mut at, step, m.sector, 0.9) {
                            let slide =
                                Vec3::new(-flat_to.z, 0.0, flat_to.x) * m.side * stats.speed * dt;
                            self.advance(ctx, &mut at, slide, m.sector, 0.9);
                        }
                        m.phase += dt * 4.0;
                    }
                    at.y = stats.height + m.phase.sin().abs() * 0.05;
                    m.yaw = (-flat_to.x).atan2(-flat_to.z);
                    rotation = Quat::from_rotation_y(m.yaw);
                    if sight && m.cooldown <= 0.0 && distance < 34.0 {
                        m.cooldown = stats.interval;
                        let muzzle = at + Vec3::new(0.0, 0.3, 0.0);
                        for fan in -2..=2 {
                            let direction = Quat::from_rotation_y(fan as f32 * 0.11)
                                * to_player.normalize_or_zero();
                            self.launch(
                                ctx,
                                muzzle + direction * 1.3,
                                direction,
                                stats.bolt_speed,
                                stats.damage,
                            );
                        }
                        self.sound_at(ctx, "bolt", 0.8, at);
                    }
                }
                _ => continue,
            }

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

    // ----- The Warden ------------------------------------------------------------------------

    /// Places the core's shell and its nodes for the phase it is in.
    pub(crate) fn place_warden(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.warden_spin += dt;
        let core = Vec3::from(CORE);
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
        self.sound(ctx, "warden", 0.9);
    }

    pub(crate) fn run_warden(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if self.warden_phase == 3 {
            return;
        }
        self.place_warden(ctx, dt);
        let player = ctx.transform().translation;
        if self.warden_phase == 0 {
            // It wakes when someone walks into its room.
            if self.sector == 4 && player.z < SECTORS[4].z0 - 3.0 {
                self.raise_nodes(ctx);
                self.announce("THE WARDEN", "Four nodes hold its shell shut. Break them.");
            }
            return;
        }
        if self.warden_phase == 2 {
            self.warden_timer -= dt;
            if self.warden_timer <= 0.0 {
                // The shell closes, the nodes come back, and it calls for help.
                self.raise_nodes(ctx);
                self.spawn_machine(ctx, 4, SCOUT, -10.0, CORE[2] + 6.0);
                self.spawn_machine(ctx, 4, SCOUT, 10.0, CORE[2] - 6.0);
                self.say("The shell has closed");
            }
        }

        let core = Vec3::from(CORE);
        let chest = player + Vec3::new(0.0, 0.35, 0.0);
        self.warden_attack -= dt;
        self.warden_ring -= dt;
        // Angrier as it is worn down.
        let rage = 1.0 + (1.0 - self.warden_health / WARDEN_HEALTH) * 0.8;
        if self.warden_attack <= 0.0 && self.sees(ctx, core, chest) {
            self.warden_attack = 1.7 / rage;
            let aim = (chest - core).normalize_or_zero();
            for fan in -1..=1 {
                let direction = Quat::from_rotation_y(fan as f32 * 0.09) * aim;
                self.launch(ctx, core + direction * 2.2, direction, 19.0, 9.0);
            }
            self.sound_at(ctx, "bolt", 0.9, core);
        }
        if self.warden_ring <= 0.0 {
            self.warden_ring = 6.5 / rage;
            // A ring at chest height: jump it, or be behind cover.
            let count = 14;
            for k in 0..count {
                let angle = k as f32 / count as f32 * std::f32::consts::TAU + self.warden_spin;
                let direction = Vec3::new(angle.cos(), 0.0, angle.sin());
                let from = Vec3::new(core.x, 1.0, core.z) + direction * 2.4;
                self.launch(ctx, from, direction, 9.0, 12.0);
            }
            self.sound_at(ctx, "warden", 0.7, core);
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
        self.barrel_fuses.iter_mut().for_each(|fuse| *fuse = 0.0);
        self.flash_timer = 0.0;
    }
}
