//! The ship: sectors, the doors between them, pickups, barrels, and the way out.

use ackee::prelude::*;

use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::{CHECKPOINT, Game, SLOTS, Screen, flat, moved};

impl Game {
    /// Whether the sector being fought has nothing left in it to fight.
    pub(crate) fn sector_clear(&self) -> bool {
        if self.sector == 4 {
            self.warden_phase == 3
        } else {
            self.machines_left(self.sector) == 0
        }
    }

    /// The door out of the current sector, and whether the player is close enough to use it.
    pub(crate) fn door_in_reach(&self, ctx: &Context<'_>) -> bool {
        let player = ctx.transform().translation;
        let door = Vec3::new(0.0, player.y, DOOR_Z[self.sector]);
        self.sector_clear()
            && self.door_progress[self.sector] <= 0.0
            && player.distance(door) < INTERACT_RANGE
    }

    /// Where the HUD's compass should point: the next door, or the pod once it is open.
    pub(crate) fn objective_point(&self) -> Vec3 {
        if self.sector == 4 && self.warden_phase != 3 {
            return Vec3::from(CORE);
        }
        Vec3::new(0.0, 1.0, DOOR_Z[self.sector] - 0.5)
    }

    pub(crate) fn objective_text(&self) -> String {
        let left = self.machines_left(self.sector);
        match (self.sector, self.warden_phase) {
            (4, 0) => "Find the Warden".into(),
            (4, 1) => format!(
                "Destroy the Warden's nodes  {}/4",
                self.node_health.iter().filter(|h| **h <= 0.0).count()
            ),
            (4, 2) => "The core is open - destroy it".into(),
            (4, _) => "Reach the escape pod".into(),
            _ if left > 0 => format!(
                "Clear the {}  -  {left} hostile{}",
                SECTORS[self.sector].name,
                if left == 1 { "" } else { "s" }
            ),
            _ => format!("Open the door to the {}", SECTORS[self.sector + 1].name),
        }
    }

    /// Wakes a sector up: puts its machines where the level says they start.
    pub(crate) fn enter_sector(&mut self, ctx: &mut Context<'_>, sector: usize) {
        self.sector = sector;
        self.sector_time = 0.0;
        // What the player's friends see, and an achievement for getting off the ring (Phase 44).
        ctx.set_presence("status", SECTORS[sector].name);
        if sector == 1 {
            ctx.unlock_achievement("breach");
        }
        for spawn in SPAWNS.iter().filter(|s| s.sector == sector) {
            self.spawn_machine(ctx, sector, spawn.kind, spawn.x, spawn.z);
        }
    }

    pub(crate) fn run_world(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let player = ctx.transform().translation;

        // Doors that have been opened finish sliding up.
        for door in 0..5 {
            let opened = door < self.sector || (door == 4 && self.door_progress[4] > 0.0);
            if opened && self.door_progress[door] < 1.0 {
                self.door_progress[door] = (self.door_progress[door] + dt / DOOR_SECONDS).min(1.0);
                self.place_door(ctx, door);
            }
        }

        if self.door_in_reach(ctx) && self.settings.pressed(ctx, Action::Interact) {
            let door = self.sector;
            self.sound(ctx, "door", 0.9);
            self.door_progress[door] = 0.01;
            if door < 4 {
                self.enter_sector(ctx, door + 1);
                self.announce(
                    SECTORS[door + 1].name.to_uppercase(),
                    format!("Sector {} of {}", door + 2, SECTORS.len()),
                );
                // A checkpoint, on the threshold: the door open and the next room still asleep.
                self.save_to(ctx, SLOTS[CHECKPOINT]);
                self.sound(ctx, "checkpoint", 0.5);
                self.say("Checkpoint saved");
            }
            self.place_doors(ctx);
        }

        // Through the last door and into the pod: that is the game.
        if self.warden_phase == 3 && player.z < DOOR_Z[4] - 2.0 {
            self.score += (self.health as u32) * 10;
            ctx.unlock_achievement("escape");
            ctx.submit_score("score", i64::from(self.score));
            self.sound(ctx, "win", 0.9);
            self.open_menu(ctx, Screen::Won);
            return;
        }

        self.run_pickups(ctx, player);
    }

    fn run_pickups(&mut self, ctx: &mut Context<'_>, player: Vec3) {
        for (index, spot) in PICKUPS.iter().enumerate() {
            if self.taken & (1 << index) != 0 {
                continue;
            }
            let entity = self.handles.pickups[index];
            let at = Vec3::new(
                spot.x,
                0.9 + (self.clock * 2.0 + index as f32).sin() * 0.12,
                spot.z,
            );
            if (at.z - player.z).abs() < 45.0 {
                ctx.set_transform_of(
                    entity,
                    &Transform {
                        rotation: Quat::from_rotation_y(self.clock * 1.5 + index as f32),
                        ..flat(at.x, at.y, at.z)
                    },
                );
            }
            let near = (spot.x - player.x).hypot(spot.z - player.z) < PICKUP_RANGE;
            if !near || !self.take(ctx, spot.kind) {
                continue;
            }
            self.taken |= 1 << index;
            ctx.set_transform_of(entity, &flat(index as f32 * 2.0, PARK_Y, -20.0));
            self.sound(ctx, "pickup", 0.7);
        }
    }

    /// What a pickup does. False if the player has no use for it yet, and it stays where it is.
    fn take(&mut self, ctx: &mut Context<'_>, kind: usize) -> bool {
        match kind {
            0 => {
                if self.health >= MAX_HEALTH {
                    return false;
                }
                // Healing is a gameplay effect too (Phase 54b); the attribute's top holds it.
                let me = ctx.entity();
                ctx.apply_effect(me, MEDKIT_EFFECT, false);
                self.pull_vitals(ctx);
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
        let lift = self.door_progress[door] * (DOOR_HEIGHT + 0.1);
        let at = Vec3::new(0.0, DOOR_HEIGHT / 2.0 + lift, DOOR_Z[door]);
        ctx.set_transform_of(entity, &moved(ctx, entity, at));
    }

    /// Doors where their progress says, and each one's light red or green.
    pub(crate) fn place_doors(&self, ctx: &mut Context<'_>) {
        for (door, door_z) in DOOR_Z.iter().enumerate() {
            self.place_door(ctx, door);
            let open = self.door_progress[door] > 0.0;
            let lamp = Vec3::new(0.0, DOOR_HEIGHT + 0.3, door_z + 0.9);
            let away = Vec3::new(door as f32 * 2.0, PARK_Y, 30.0);
            let (red, green) = if open { (away, lamp) } else { (lamp, away) };
            ctx.set_transform_of(self.handles.door_locked[door], &flat(red.x, red.y, red.z));
            ctx.set_transform_of(
                self.handles.door_open[door],
                &flat(green.x, green.y, green.z),
            );
        }
    }

    pub(crate) fn place_pickups(&self, ctx: &mut Context<'_>) {
        for (index, spot) in PICKUPS.iter().enumerate() {
            let at = if self.taken & (1 << index) != 0 {
                flat(index as f32 * 2.0, PARK_Y, -20.0)
            } else {
                flat(spot.x, 0.9, spot.z)
            };
            ctx.set_transform_of(self.handles.pickups[index], &at);
        }
    }

    pub(crate) fn place_barrels(&self, ctx: &mut Context<'_>) {
        for (index, [x, z]) in BARRELS.iter().enumerate() {
            let barrel = self.handles.barrels[index];
            ctx.set_transform_of(barrel, &flat(*x, 0.6, *z));
            ctx.set_velocity(barrel, Vec3::ZERO);
            ctx.set_angular_velocity(barrel, Vec3::ZERO);
        }
    }
}
