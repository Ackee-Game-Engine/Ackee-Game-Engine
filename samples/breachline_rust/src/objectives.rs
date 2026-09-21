//! What a sector asks of the player, and what answering it does.
//!
//! Every sector has one objective, and meeting it unlocks the door out. Which one it is comes
//! from the level's table, so this module is the only place that knows how any of them is met:
//! the door, the HUD and the compass all ask here rather than counting anything themselves.
//!
//! Waves hang off the same counter. A spawn belongs to a wave, wave zero is what is waiting
//! when the sector is entered, and wave `k` arrives when the objective has been answered `k`
//! times - the `k`th item carried off, the `k`th console worked - or, where there is nothing
//! to count, when the room has been emptied or held long enough. That is what keeps a room
//! from being a checklist done in peace.

use ackee::prelude::*;

use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::{Game, flat, hud::clock_text};

/// English enough for a HUD line: what more than one of a thing is called.
pub(crate) fn plural(name: &str) -> String {
    let sibilant = ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| name.ends_with(end));
    format!("{name}{}", if sibilant { "es" } else { "s" })
}

impl Game {
    /// Whether the player is in a sector. The box is drawn in a metre from the walls, so that
    /// standing in a doorway is not yet being in the room; its deck and ceiling are left a
    /// metre of slack instead, since a player standing on the deck is already at its height
    /// and one under thrust is somewhere near the ceiling. The first sector counts from the
    /// start: it is where the player is put.
    pub(crate) fn inside_sector(&self, ctx: &Context<'_>, sector: usize) -> bool {
        if sector == 0 {
            return true;
        }
        let bounds = &self.level().sectors[sector];
        let at = ctx.transform().translation;
        at.x > bounds.lo[0] + 1.0
            && at.x < bounds.hi[0] - 1.0
            && at.z > bounds.lo[2] + 1.0
            && at.z < bounds.hi[2] - 1.0
            && at.y > bounds.lo[1] - 1.0
            && at.y < bounds.hi[1] + 1.0
    }

    /// The last wave a sector has anything in.
    fn last_wave(&self, sector: usize) -> u32 {
        self.level()
            .spawns
            .iter()
            .filter(|spawn| spawn.sector == sector)
            .map(|spawn| spawn.wave)
            .max()
            .unwrap_or(0)
    }

    /// How far along a sector's objective is, out of how far it has to go. Nothing, for the
    /// objectives that are not counted out.
    pub(crate) fn objective_count(&self, sector: usize) -> Option<(u32, u32)> {
        let wanted = match self.level().sectors[sector].objective {
            Objective::Collect(n) | Objective::Destroy(n) | Objective::Activate(n) => n,
            _ => return None,
        };
        Some((self.progress[sector].min(wanted), wanted))
    }

    /// Whether a sector's objective has been met. A sector the player has already left was
    /// left through its door, which is the only way out of one.
    pub(crate) fn objective_done(&self, sector: usize) -> bool {
        if sector < self.sector {
            return true;
        }
        if sector > self.sector {
            return false;
        }
        match self.level().sectors[sector].objective {
            // Every wave it has is out, and every machine of them is dead.
            Objective::Clear => {
                self.waves[sector] > self.last_wave(sector) && self.machines_left(sector) == 0
            }
            Objective::Collect(_) | Objective::Destroy(_) | Objective::Activate(_) => self
                .objective_count(sector)
                .is_some_and(|(done, wanted)| done >= wanted),
            Objective::Hold(seconds) => self.hold_timer >= seconds,
            Objective::Boss => self.warden_phase == 3,
            Objective::Reach => true,
        }
    }

    /// Whether the sector being fought is answered: what the door out of it waits for.
    pub(crate) fn sector_clear(&self) -> bool {
        self.objective_done(self.sector)
    }

    /// Wakes a sector up: puts the machines that are waiting in it where the level says.
    pub(crate) fn enter_sector(&mut self, ctx: &mut Context<'_>, sector: usize) {
        self.sector = sector;
        self.sector_time = 0.0;
        self.hold_timer = 0.0;
        self.console_near = None;
        self.console_timer = 0.0;
        self.spawn_wave(ctx, sector, 0);
        self.waves[sector] = self.waves[sector].max(1);
    }

    fn spawn_wave(&mut self, ctx: &mut Context<'_>, sector: usize, wave: u32) {
        for spawn in self.level().spawns {
            if spawn.sector == sector && spawn.wave == wave {
                self.spawn_machine(ctx, sector, spawn.kind, Vec3::from(spawn.at));
            }
        }
    }

    pub(crate) fn run_objectives(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let sector = self.sector;
        self.run_items(ctx);
        self.run_consoles(ctx, dt);
        if let Objective::Hold(_) = self.level().sectors[sector].objective
            && self.inside_sector(ctx, sector)
        {
            self.hold_timer += dt;
        }
        self.run_waves(ctx);
        // Announced once and only once: the moment a target dies is inside a shot, which is
        // long before this runs, so the flag is what says whether it has been said yet.
        if self.objective_done(sector) && self.announced & (1 << sector) == 0 {
            self.announced |= 1 << sector;
            self.objective_met(ctx, sector);
        }
        self.run_escape(ctx, dt);
    }

    /// The next wave, if what it was waiting for has happened. More than one can come due at
    /// once - a wave with nothing in it, in a sector whose waves are not evenly spread.
    fn run_waves(&mut self, ctx: &mut Context<'_>) {
        let sector = self.sector;
        let last = self.last_wave(sector);
        while self.waves[sector] <= last {
            let wave = self.waves[sector];
            let due = match self.level().sectors[sector].objective {
                Objective::Clear => self.machines_left(sector) == 0,
                Objective::Hold(_) => self.hold_timer >= HOLD_WAVE_SECONDS * wave as f32,
                _ => self.progress[sector] >= wave,
            };
            if !due {
                break;
            }
            self.waves[sector] = wave + 1;
            self.spawn_wave(ctx, sector, wave);
            self.sound(ctx, "wave", 0.7);
            self.say("More of them are coming");
        }
    }

    /// A sector has been answered: the door out unlocks, its lamp goes green, and on a level
    /// that gives you a clock, the clock starts.
    fn objective_met(&mut self, ctx: &mut Context<'_>, sector: usize) {
        let level = self.level();
        self.sound(ctx, "objective", 0.8);
        let name = level.sectors[sector].name.to_uppercase();
        if sector == self.last_sector() && level.escape_seconds > 0.0 {
            self.escaping = true;
            self.escape_left = level.escape_seconds;
            self.countdown_said = level.escape_seconds.ceil() as u32 + 1;
            // Every door in the level unlatches at once: the way out is the way back.
            for door in &mut self.door_progress {
                *door = door.max(0.01);
            }
            self.sound(ctx, "alarm", 0.9);
            self.announce("GET OUT", "Every door is open. Run.");
        } else if sector == self.last_sector() {
            self.announce(name, "The way out is open.");
        } else {
            self.announce(name, "Sector secure. The door is unlocked.");
        }
        self.place_doors(ctx);
    }

    /// The clock a level starts when its last objective is met: the way out is live from the
    /// moment it starts, and nothing else matters until it is reached.
    fn run_escape(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.escaping {
            return;
        }
        self.escape_left -= dt;
        let whole = self.escape_left.ceil().max(0.0) as u32;
        if whole < self.countdown_said {
            self.countdown_said = whole;
            if (1..10).contains(&whole) {
                self.sound(ctx, "countdown", 0.7);
            }
        }
        if self.escape_left <= 0.0 {
            self.escape_left = 0.0;
            self.escaping = false;
            let at = ctx.transform().translation;
            self.hurt_player(ctx, 10_000.0, at);
        }
    }

    // ----- Things to carry off ----------------------------------------------------------------

    fn run_items(&mut self, ctx: &mut Context<'_>) {
        let level = self.level();
        if level.items.is_empty() {
            return;
        }
        let player = ctx.transform().translation;
        for (index, spot) in level.items.iter().enumerate() {
            if self.items_taken & (1 << index) != 0 {
                continue;
            }
            let at = Vec3::from(*spot);
            let bob = (self.clock * 1.8 + index as f32).sin() * 0.14;
            ctx.set_transform_of(
                self.handles.items[index],
                &Transform {
                    rotation: Quat::from_rotation_y(self.clock * 1.1 + index as f32),
                    ..flat(at.x, at.y + bob, at.z)
                },
            );
            if player.distance(at) > ITEM_RANGE {
                continue;
            }
            self.items_taken |= 1 << index;
            self.progress[self.sector] += 1;
            self.park_item(ctx, index);
            self.sound(ctx, "item", 0.8);
            let taken = self.items_taken.count_ones();
            self.say(format!("{} taken  -  {taken}", level.item_name));
        }
    }

    fn park_item(&self, ctx: &mut Context<'_>, index: usize) {
        ctx.set_transform_of(
            self.handles.items[index],
            &flat(index as f32 * 2.0, PARK_Y, -60.0),
        );
    }

    /// Items where they start, or parked if they have been carried off.
    pub(crate) fn place_items(&self, ctx: &mut Context<'_>) {
        for (index, spot) in self.level().items.iter().enumerate() {
            if self.items_taken & (1 << index) != 0 {
                self.park_item(ctx, index);
            } else {
                ctx.set_transform_of(self.handles.items[index], &flat(spot[0], spot[1], spot[2]));
            }
        }
    }

    // ----- Consoles to work -------------------------------------------------------------------

    /// The console the player is near enough to work, if there is one left to work.
    pub(crate) fn console_in_reach(&self, ctx: &Context<'_>) -> Option<usize> {
        let player = ctx.transform().translation;
        let mut best: Option<(usize, f32)> = None;
        for (index, at) in self.level().consoles.iter().enumerate() {
            if self.consoles_done & (1 << index) != 0 {
                continue;
            }
            let distance = (player.x - at[0]).hypot(player.z - at[2]);
            if distance < CONSOLE_RANGE && best.is_none_or(|(_, near)| distance < near) {
                best = Some((index, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Working a console: Interact held, in reach, for as long as the level says. Letting go
    /// or walking away loses it - a console is a place the player has to stand still in.
    fn run_consoles(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let level = self.level();
        if level.consoles.is_empty() {
            return;
        }
        let near = self.console_in_reach(ctx);
        if near != self.console_near {
            self.console_near = near;
            self.console_timer = 0.0;
        }
        let Some(index) = near else {
            return;
        };
        if !self.settings.down(ctx, Action::Interact) {
            self.console_timer = 0.0;
            return;
        }
        self.console_timer += dt;
        self.console_tick -= dt;
        if self.console_tick <= 0.0 {
            self.console_tick = CONSOLE_TICK;
            self.sound(ctx, "console_tick", 0.4);
        }
        if self.console_timer < level.console_seconds {
            return;
        }
        self.console_timer = 0.0;
        self.console_near = None;
        self.consoles_done |= 1 << index;
        self.progress[self.sector] += 1;
        self.sound(ctx, "console_done", 0.8);
        self.say(format!("{} online", level.console_name));
    }

    // ----- What the HUD asks -------------------------------------------------------------------

    /// What the player is being asked to do, in a line.
    pub(crate) fn objective_text(&self) -> String {
        let level = self.level();
        if self.escaping {
            return "Get off before the clock does".to_string();
        }
        let sector = &level.sectors[self.sector];
        let done = self.objective_done(self.sector);
        if done {
            return self.way_on_text();
        }
        match sector.objective {
            Objective::Clear => {
                let left = self.machines_left(self.sector);
                format!(
                    "Clear the {}  -  {left} hostile{}",
                    sector.name,
                    if left == 1 { "" } else { "s" }
                )
            }
            Objective::Collect(wanted) => format!(
                "Recover {}  {}/{wanted}",
                plural(level.item_name),
                self.progress[self.sector].min(wanted)
            ),
            Objective::Destroy(wanted) => format!(
                "Destroy {}  {}/{wanted}",
                plural(level.target_name),
                self.progress[self.sector].min(wanted)
            ),
            Objective::Activate(wanted) => format!(
                "Work the {}  {}/{wanted}",
                plural(level.console_name),
                self.progress[self.sector].min(wanted)
            ),
            Objective::Hold(seconds) => format!(
                "Hold the {}  {}",
                sector.name,
                clock_text((seconds - self.hold_timer).max(0.0))
            ),
            Objective::Boss => match self.warden_phase {
                0 => format!("Find the {}", self.boss_name()),
                1 => format!(
                    "Destroy the {}'s nodes  {}/4",
                    self.boss_name(),
                    self.node_health.iter().filter(|h| **h <= 0.0).count()
                ),
                _ => "The core is open - destroy it".to_string(),
            },
            Objective::Reach => self.way_on_text(),
        }
    }

    /// Where an answered sector sends the player: the next room, or off the level.
    fn way_on_text(&self) -> String {
        let level = self.level();
        if self.sector == self.last_sector() {
            if self.door_progress[self.sector] > 0.0 {
                "Reach the way out".to_string()
            } else {
                "Open the last door".to_string()
            }
        } else {
            format!(
                "Open the door to the {}",
                level.sectors[self.sector + 1].name
            )
        }
    }

    pub(crate) fn boss_name(&self) -> &'static str {
        match self.level().boss.as_ref().map(|boss| boss.kind) {
            Some(1) => "Overmind",
            _ => "Warden",
        }
    }

    /// Where the HUD's compass should point: whatever is left of the objective, then the door
    /// out, then the way off the level.
    pub(crate) fn objective_point(&self, ctx: &Context<'_>) -> Vec3 {
        let level = self.level();
        let exit = Vec3::from(level.exit);
        if self.escaping {
            return exit;
        }
        if !self.objective_done(self.sector) {
            let player = ctx.transform().translation;
            let nearest = |spots: &[[f32; 3]], live: &dyn Fn(usize) -> bool| -> Option<Vec3> {
                spots
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| live(*index))
                    .map(|(_, at)| Vec3::from(*at))
                    .min_by(|a, b| a.distance(player).total_cmp(&b.distance(player)))
            };
            let point = match level.sectors[self.sector].objective {
                Objective::Collect(_) => {
                    nearest(level.items, &|index| self.items_taken & (1 << index) == 0)
                }
                Objective::Destroy(_) => nearest(level.targets, &|index| {
                    self.target_health
                        .get(index)
                        .is_some_and(|left| *left > 0.0)
                }),
                Objective::Activate(_) => nearest(level.consoles, &|index| {
                    self.consoles_done & (1 << index) == 0
                }),
                Objective::Boss => level.boss.as_ref().map(|boss| Vec3::from(boss.core)),
                _ => None,
            };
            if let Some(point) = point {
                return point;
            }
        }
        if self.sector == self.last_sector() && self.door_progress[self.sector] > 0.0 {
            return exit;
        }
        let foot = level.doors[self.sector].foot;
        Vec3::new(foot[0], foot[1] + 1.0, foot[2])
    }
}
