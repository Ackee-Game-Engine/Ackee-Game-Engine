//! The level: the doors between its sectors, its pickups, its barrels, and the way out.
//!
//! Nothing here knows the shape of any one level. A door is a threshold and a lamp, a sector
//! is a box, and the way out is a point with a radius round it; where those are is the level
//! table's business.

use ackee::prelude::*;

use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::{CHECKPOINT, Game, SLOTS, Screen, campaign::mission_label, flat, moved};

impl Game {
    /// The door out of the current sector, and whether the player is close enough to use it.
    /// A console under the hand comes first: both are Interact, and only one of them can be
    /// what the player meant.
    pub(crate) fn door_in_reach(&self, ctx: &Context<'_>) -> bool {
        if self.console_in_reach(ctx).is_some() {
            return false;
        }
        let player = ctx.transform().translation;
        let foot = self.level().doors[self.sector].foot;
        let door = Vec3::new(foot[0], player.y, foot[2]);
        self.sector_clear()
            && self.door_progress[self.sector] <= 0.0
            && player.distance(door) < INTERACT_RANGE
    }

    /// Whether the way off the level is open: the last door is up, or a clock is running and
    /// every door went with it.
    pub(crate) fn exit_live(&self) -> bool {
        let last = self.last_sector();
        self.sector == last && (self.escaping || self.door_progress[last] > 0.0)
    }

    pub(crate) fn run_world(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;

        // Doors that have been unlatched finish sliding up.
        for door in 0..self.door_progress.len() {
            if self.door_progress[door] > 0.0 && self.door_progress[door] < 1.0 {
                self.door_progress[door] = (self.door_progress[door] + dt / DOOR_SECONDS).min(1.0);
                self.place_door(ctx, door);
            }
        }

        if self.door_in_reach(ctx) && self.settings.pressed(ctx, Action::Interact) {
            let door = self.sector;
            let last = self.last_sector();
            self.sound(ctx, "door", 0.9);
            self.door_progress[door] = 0.01;
            if door < last {
                self.enter_sector(ctx, door + 1);
                let sectors = self.level().sectors;
                self.announce(
                    sectors[door + 1].name.to_uppercase(),
                    format!("Sector {} of {}", door + 2, sectors.len()),
                );
                // A checkpoint, on the threshold: the door open and the next room still asleep.
                self.save_to(ctx, SLOTS[CHECKPOINT]);
                self.sound(ctx, "checkpoint", 0.5);
                self.say("Checkpoint saved");
            }
            self.place_doors(ctx);
        }

        // Through the last door and away: that is the mission.
        if self.exit_live()
            && player.distance(Vec3::from(self.level().exit)) < self.level().exit_radius
        {
            self.escaping = false;
            self.finish_run(ctx);
            self.sound(ctx, "win", 0.9);
            self.open_menu(ctx, Screen::Won);
            return;
        }

        self.run_pickups(ctx, player);
    }

    fn run_pickups(&mut self, ctx: &mut Context<'_>, player: Vec3) {
        let level = self.level();
        for (index, spot) in level.pickups.iter().enumerate() {
            if self.taken & (1 << index) != 0 {
                continue;
            }
            let entity = self.handles.pickups[index];
            let home = Vec3::from(spot.at);
            let at = Vec3::new(
                home.x,
                home.y + (self.clock * 2.0 + index as f32).sin() * 0.12,
                home.z,
            );
            if home.distance(player) < 45.0 {
                ctx.set_transform_of(
                    entity,
                    &Transform {
                        rotation: Quat::from_rotation_y(self.clock * 1.5 + index as f32),
                        ..flat(at.x, at.y, at.z)
                    },
                );
            }
            let near = (home.x - player.x).hypot(home.z - player.z) < PICKUP_RANGE
                && (home.y - player.y).abs() < 2.0;
            if !near {
                continue;
            }
            if !self.take(spot.kind) {
                // Left where it is, and the player told why: it will be wanted later.
                if self.toast_timer <= 0.0 {
                    self.say(if spot.kind == 0 {
                        "Health full - it will keep"
                    } else {
                        "Ammunition full - it will keep"
                    });
                }
                continue;
            }
            self.taken |= 1 << index;
            ctx.set_transform_of(entity, &flat(index as f32 * 2.0, PARK_Y, -20.0));
            self.sound(ctx, "pickup", 0.7);
        }
    }

    /// What a pickup does. False if the player has no use for it yet, and it stays where it is.
    fn take(&mut self, kind: usize) -> bool {
        match kind {
            0 => {
                if self.health >= MAX_HEALTH {
                    return false;
                }
                self.health = (self.health + HEALTH_PICKUP).min(MAX_HEALTH);
                self.say(format!("+{HEALTH_PICKUP:.0} health"));
            }
            1 => {
                let mut any = false;
                for (slot, weapon) in WEAPONS.iter().enumerate() {
                    if self.owned[slot] && self.reserve[slot] < weapon.reserve_max {
                        self.reserve[slot] =
                            (self.reserve[slot] + weapon.pickup).min(weapon.reserve_max);
                        any = true;
                    }
                }
                if !any {
                    return false;
                }
                self.say("Ammunition");
            }
            _ => {
                let slot = kind - 1;
                let weapon = &WEAPONS[slot];
                // A gun the player already carries - which a later mission may well have been
                // started with - is rounds for it, not a gun again.
                if self.owned[slot] {
                    if self.reserve[slot] >= weapon.reserve_max {
                        return false;
                    }
                    self.reserve[slot] =
                        (self.reserve[slot] + weapon.pickup).min(weapon.reserve_max);
                    self.say(format!("{} rounds", weapon.name));
                    return true;
                }
                self.owned[slot] = true;
                self.mag[slot] = WEAPONS[slot].magazine;
                self.reserve[slot] = WEAPONS[slot].reserve;
                self.switch_to(slot);
                let key = self
                    .settings
                    .key_name([Action::Weapon2, Action::Weapon3][slot - 1]);
                self.announce(WEAPONS[slot].name, format!("Press [{key}] to draw it"));
            }
        }
        true
    }

    fn place_door(&self, ctx: &mut Context<'_>, door: usize) {
        let entity = self.handles.doors[door];
        let foot = self.level().doors[door].foot;
        let lift = self.door_progress[door] * (DOOR_HEIGHT + 0.1);
        let at = Vec3::new(foot[0], foot[1] + DOOR_HEIGHT / 2.0 + lift, foot[2]);
        ctx.set_transform_of(entity, &moved(ctx, entity, at));
    }

    /// Doors where their progress says, and each one's lamp red or green. Green is the sector
    /// being answered, which is what the lamp is there to say - not the door being open.
    pub(crate) fn place_doors(&self, ctx: &mut Context<'_>) {
        for (door, spot) in self.level().doors.iter().enumerate() {
            self.place_door(ctx, door);
            let unlocked = self.door_progress[door] > 0.0 || self.objective_done(door);
            let lamp = Vec3::from(spot.lamp);
            let away = Vec3::new(door as f32 * 2.0, PARK_Y, 30.0);
            let (red, green) = if unlocked { (away, lamp) } else { (lamp, away) };
            ctx.set_transform_of(self.handles.door_locked[door], &flat(red.x, red.y, red.z));
            ctx.set_transform_of(
                self.handles.door_open[door],
                &flat(green.x, green.y, green.z),
            );
        }
    }

    pub(crate) fn place_pickups(&self, ctx: &mut Context<'_>) {
        for (index, spot) in self.level().pickups.iter().enumerate() {
            let at = if self.taken & (1 << index) != 0 {
                flat(index as f32 * 2.0, PARK_Y, -20.0)
            } else {
                flat(spot.at[0], spot.at[1], spot.at[2])
            };
            ctx.set_transform_of(self.handles.pickups[index], &at);
        }
    }

    pub(crate) fn place_barrels(&self, ctx: &mut Context<'_>) {
        for (index, at) in self.level().barrels.iter().enumerate() {
            let barrel = self.handles.barrels[index];
            ctx.set_transform_of(barrel, &flat(at[0], at[1], at[2]));
            ctx.set_velocity(barrel, Vec3::ZERO);
            ctx.set_angular_velocity(barrel, Vec3::ZERO);
        }
    }

    /// Things to destroy where they stand, or parked once they are gone.
    pub(crate) fn place_targets(&self, ctx: &mut Context<'_>) {
        for (index, at) in self.level().targets.iter().enumerate() {
            let alive = self
                .target_health
                .get(index)
                .is_some_and(|left| *left > 0.0);
            let place = if alive {
                flat(at[0], at[1], at[2])
            } else {
                flat(index as f32 * 2.0, PARK_Y, -70.0)
            };
            ctx.set_transform_of(self.handles.targets[index], &place);
        }
    }

    /// What the pause screen and the save slots call where the player is.
    pub(crate) fn where_text(&self) -> String {
        format!(
            "{}  {}  -  Sector {} of {}",
            mission_label(self.level),
            self.level().name,
            self.sector + 1,
            self.level().sectors.len()
        )
    }
}
