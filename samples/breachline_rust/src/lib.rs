//! Breachline: a first-person shooter, ten missions long, that begins aboard the freighter
//! *Halcyon Drift*.
//!
//! A mission is sectors in an order. Each sector asks something - clear it, carry off what is
//! in it, break what is in it, work its consoles, hold it, or kill what runs it - and meeting
//! that unlocks the door out. Through the last door is the way off, and some missions start a
//! clock the moment the last objective is met. Finish one and the next is unlocked, and what
//! is left of the player's health and magazines goes with them into it.
//!
//! A level is described once and written twice, by
//! `cargo run -p ackee_engine --example make_breachline_assets`: as a scene file, which is
//! what the engine loads, and as a row of `layout.rs`, which is what this code reads to know
//! where everything starts. Nothing here may disagree with that table, and nothing here should
//! assume the shape of any one level: which mission is being played is the scene's `level`
//! global, and everything else follows from `LEVELS[level]`.
//!
//! The whole game is this one component, on the `Player` entity (because `move_character`
//! moves the entity the component is on). Everything else in the scene is plain data, in the
//! scene from the start and parked below the deck when not in play.
//!
//! Going from one mission to the next is `ctx.load_scene`: the next level's scene file
//! replaces this one, the component goes with it, and the globals the new file does not name -
//! `boot` and the `carry_*` set - are what the mission that is leaving tells the one that is
//! arriving.
//!
//! What a save must hold is written into globals just before saving (`store`) and read back
//! on begin play (`restore`); the engine saves where every entity is, and which scene it was.
//! Globals are also what `save_peek` can read out of a slot without loading it, which is how
//! the slot list shows what each save is, and how `Continue` finds the newest.
//!
//! Defaults: WASD, mouse to look (arrows too), Space jump, Shift sprint, C or Left Alt dash,
//! Mouse 1 or Left Ctrl fire, Mouse 2 aim, V melee, R reload, E interact, F flashlight, 1 2 3
//! and Q for weapons, Esc to pause. All of them but Esc can be changed in the options menu.
//!
//! The shooting is built on a few loops borrowed from the shooters it admires. A machine's
//! glowing eye is its weak point, and swells before it fires. Kills in quick succession are a
//! chain, and each is worth more. What the player is short of is what machines tend to leave
//! behind, and a strike with the stock always works, so a run never dead-ends on an empty gun.
//!
//! The two missions out of doors have weather (ABI 1.15): `weather`, `set_weather` and
//! `set_weather_preset` walk a dust storm onto Cinder Plain and a blizzard onto Frost Shelf as
//! the mission is answered, `time_of_day` is the clock on the HUD, `weather_events` is what a
//! bolt lands by, and the wind out of the same state leans on the player. Every mission has a
//! looping bed under it - `play_loop`, `set_loop_volume` and `stop_loop` - and on the planets
//! its voice follows the wind and the snow. All of it is `weather.rs`.

use std::collections::HashMap;

use ackee::prelude::*;

mod campaign;
mod combat;
mod hud;
// Generated, and a table rather than code: it describes every level in full, and the parts of
// it the game has no use for yet - the shells a mortar will fly, which way a door's wall faces
// - are there for the tasks that will want them.
#[allow(dead_code)]
mod layout;
mod machines;
mod menus;
mod movement;
mod objectives;
mod settings;
mod tuning;
mod ui;
mod weather;
mod world;

use combat::{Bolt, Drop, Machine, Target};
use layout::*;
use machines::Shell;
use settings::Settings;
use tuning::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Screen {
    #[default]
    Main,
    /// The mission list: everything unlocked so far, and what it was worth.
    Missions,
    /// What the mission is, before it starts. The game is paused behind it.
    Briefing,
    Play,
    Pause,
    Options,
    Slots,
    Dead,
    /// A mission finished: what it was worth, and where to go next.
    Won,
}

/// What the `boot` global says a fresh scene is for. It is a global no scene file names, so a
/// reload or a `load_scene` is the one thing that leaves it alone.
const BOOT_MENU: f64 = 0.0;
const BOOT_NEW_GAME: f64 = 1.0;

pub(crate) const SLOTS: [&str; 4] = ["slot1", "slot2", "slot3", "checkpoint"];
pub(crate) const CHECKPOINT: usize = 3;

/// Everything in the scene the game moves, found by name once.
#[derive(Debug, Default)]
pub(crate) struct Handles {
    pub camera: Entity,
    pub flashlight: Entity,
    pub muzzle: Entity,
    pub guns: [Entity; 3],
    /// One a sector: the door out of it.
    pub doors: Vec<Entity>,
    pub door_locked: Vec<Entity>,
    pub door_open: Vec<Entity>,
    pub warden: Entity,
    pub warden_shell: Entity,
    pub nodes: [Entity; 4],
    pub tracers: Vec<Entity>,
    pub sparks: Vec<Entity>,
    pub booms: Vec<Entity>,
    pub boom_lights: Vec<Entity>,
    pub pickups: Vec<Entity>,
    pub crates: Vec<Entity>,
    pub barrels: Vec<Entity>,
    /// What an `Objective::Collect` collects, and what an `Objective::Destroy` destroys.
    pub items: Vec<Entity>,
    pub targets: Vec<Entity>,
}

/// The records a finished mission is held up against, for the difficulty it was played on.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Records {
    pub score: u32,
    /// Seconds; zero if the mission has never been finished.
    pub time: f32,
}

/// What finishing added to the score, for the end screen to account for.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Tally {
    pub health_bonus: u32,
    pub time_bonus: u32,
    pub best_score: bool,
    pub best_time: bool,
}

#[derive(Component, Debug, Default)]
pub struct Game {
    pub(crate) resolved: bool,
    /// Which of `LEVELS` is being played: the scene's `level` global, clamped.
    pub(crate) level: usize,
    /// The scene's `dev_mode` global: shots aim themselves and nothing hurts, so that a replay,
    /// which is keys alone and cannot aim, can play. The scenes that ship have it off.
    pub(crate) dev: bool,
    pub(crate) handles: Handles,
    /// What a ray hit, from the entity it reports.
    pub(crate) targets: HashMap<Entity, Target>,
    /// Layer masks, as bits: what stops a bolt or a line of sight, and what a shot can hit.
    pub(crate) world_mask: u32,
    pub(crate) shot_mask: u32,

    /// The settings in force, and the copy the options screens edit until Apply is pressed.
    pub(crate) settings: Settings,
    pub(crate) pending: Settings,
    pub(crate) ui: ui::Ui,
    pub(crate) screen: Screen,
    /// Where Back goes from the options and the slot list.
    pub(crate) came_from: Screen,
    pub(crate) options_tab: usize,
    /// The binding cell waiting for a key: action and column.
    pub(crate) binding: Option<(usize, usize)>,
    pub(crate) saving: bool,
    pub(crate) window_height: u32,
    pub(crate) clock: f32,

    // ----- The run: all of this is stored in a save. -----
    /// Whether a mission is in progress behind the menus.
    pub(crate) running: bool,
    /// The sector being fought.
    pub(crate) sector: usize,
    pub(crate) health: f32,
    pub(crate) shield: f32,
    pub(crate) score: u32,
    pub(crate) kills: u32,
    pub(crate) shots: u32,
    pub(crate) hits: u32,
    pub(crate) time: f32,
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) weapon: usize,
    pub(crate) owned: [bool; 3],
    pub(crate) mag: [i32; 3],
    pub(crate) reserve: [i32; 3],
    pub(crate) flashlight_on: bool,
    /// Bit per pickup taken, bit per barrel burst, bit per item carried off, bit per console
    /// worked.
    pub(crate) taken: u32,
    pub(crate) burst: u32,
    pub(crate) items_taken: u32,
    pub(crate) consoles_done: u32,
    /// How far along its objective each sector is - items carried off in it, targets broken in
    /// it, consoles worked in it - and how many waves of machines it has had.
    pub(crate) progress: Vec<u32>,
    pub(crate) waves: Vec<u32>,
    /// Bit per sector whose objective has been announced, so that it is announced once.
    pub(crate) announced: u32,
    /// Seconds a sector that must be held has been held for.
    pub(crate) hold_timer: f32,
    /// What is left of each of the level's targets.
    pub(crate) target_health: Vec<f32>,
    /// Seconds left to reach the way out, on a level that gives you any, and whether the clock
    /// is running.
    pub(crate) escape_left: f32,
    pub(crate) escaping: bool,
    pub(crate) machines: Vec<Machine>,
    /// 0 asleep, 1 shielded by its nodes, 2 core open, 3 dead.
    pub(crate) warden_phase: u32,
    pub(crate) warden_health: f32,
    pub(crate) warden_timer: f32,
    pub(crate) node_health: [f32; 4],
    /// How many times the boss has shut its shell again: each time it calls for more.
    pub(crate) warden_cycles: u32,
    pub(crate) crits: u32,
    pub(crate) best_chain: u32,

    // ----- Moment to moment: not saved. -----
    pub(crate) vertical_velocity: f32,
    pub(crate) grounded: bool,
    pub(crate) sprinting: bool,
    /// What the player is carrying with them: the whole of it where there is no down, and the
    /// horizontal part of it where the deck has no grip. Nothing, on a deck that has.
    pub(crate) drift: Vec3,
    pub(crate) thruster_timer: f32,
    pub(crate) burn_timer: f32,
    /// Whether the player is standing in something that hurts, for the HUD to say so.
    pub(crate) in_hazard: bool,
    /// Seconds before a jump pad will throw the player again.
    pub(crate) pad_guard: f32,
    pub(crate) spread: f32,
    pub(crate) kick: f32,
    pub(crate) cooldown: f32,
    pub(crate) reload_timer: f32,
    pub(crate) switch_timer: f32,
    pub(crate) flash_timer: f32,
    pub(crate) since_hit: f32,
    pub(crate) sector_time: f32,
    pub(crate) door_progress: Vec<f32>,
    /// The console being worked, how far along it is, and when it last ticked.
    pub(crate) console_near: Option<usize>,
    pub(crate) console_timer: f32,
    pub(crate) console_tick: f32,
    /// The last whole second of the escape clock that was counted out loud.
    pub(crate) countdown_said: u32,
    pub(crate) bolts: Vec<Bolt>,
    /// A bombard's shells, in the air: shared by every bombard in the level.
    pub(crate) shells: Vec<Shell>,
    /// Seconds before a mite's bite may be heard again, across the whole swarm.
    pub(crate) mite_voice: f32,
    pub(crate) tracer_timers: Vec<f32>,
    pub(crate) next_tracer: usize,
    pub(crate) next_spark: usize,
    pub(crate) next_boom: usize,
    pub(crate) boom_timers: Vec<f32>,
    pub(crate) barrel_fuses: Vec<f32>,
    pub(crate) warden_attack: f32,
    pub(crate) warden_ring: f32,
    /// The second ring of an angry boss's pair, counting down; zero when none is due.
    pub(crate) warden_echo: f32,
    pub(crate) warden_warned: bool,
    pub(crate) warden_spin: f32,
    /// The Overmind's beam: seconds to the next sweep, what is left of the warning before one,
    /// what is left of the sweep itself, and the bearing it started from. None of it is saved -
    /// like the rest of the boss's clocks it starts again on a load, so that a fight loaded
    /// into is not swept in the frame it loads.
    pub(crate) beam_timer: f32,
    pub(crate) beam_charge: f32,
    pub(crate) beam_left: f32,
    pub(crate) beam_from: f32,
    pub(crate) beam_said: bool,
    /// Whether the two tracers at the end of the pool are a beam at the moment. They belong to
    /// the player's shots the rest of the time, and are only put away if a sweep drew them.
    pub(crate) beam_drawn: bool,
    /// Whether the Overmind has been worn past the point of holding anything back. It follows
    /// from what is left of it, so a load works it out again rather than reading it back.
    pub(crate) enraged: bool,
    /// Whether the player has been told what an aegis's shield does.
    pub(crate) said_shield: bool,
    pub(crate) drops: Vec<Drop>,
    /// Seconds left in which a jump still counts after the deck ran out, and in which a press
    /// of the jump key is remembered before it comes back.
    pub(crate) coyote: f32,
    pub(crate) jump_buffer: f32,
    pub(crate) dash_timer: f32,
    pub(crate) dash_cooldown: f32,
    pub(crate) dash_direction: Vec3,
    /// How far up the sights are, 0 to 1.
    pub(crate) aim: f32,
    pub(crate) melee_timer: f32,
    /// Metres a second, measured: what a scout leads its shots by.
    pub(crate) velocity: Vec3,
    /// The walk cycle, the dip of a landing, the shake of a blast, the gun trailing the mouse.
    pub(crate) stride: f32,
    pub(crate) land_dip: f32,
    pub(crate) shake: f32,
    pub(crate) sway: Vec2,
    /// The field of view the camera has been given, so it is only given another when it changes.
    pub(crate) fov_now: f32,
    pub(crate) chain: u32,
    pub(crate) chain_timer: f32,

    // ----- The sky: none of it saved, all of it derived again on a load. -----
    /// Whether the scene has a `weather` section at all. Every mission but the two planets is
    /// a scene without one, and answers `None` to every reading call.
    pub(crate) weather_on: bool,
    /// Local solar time in hours, and the wind: metres a second, and the bearing clockwise
    /// from north of where it blows towards.
    pub(crate) hour: f32,
    pub(crate) wind_speed: f32,
    pub(crate) wind_bearing: f32,
    /// The step of the mission's weather that has been applied; -1 before any has been.
    pub(crate) weather_step: i32,
    /// A field change waiting for the preset it belongs to to arrive, and the seconds left
    /// before it is due.
    pub(crate) pin_due: bool,
    pub(crate) pin_left: f32,
    pub(crate) pin_wind: f32,
    pub(crate) pin_fog: f32,
    pub(crate) pin_rate: f32,
    /// Bolts that have come down on the player, and what is left of the white one leaves.
    pub(crate) strikes: u32,
    pub(crate) bolt_flash: f32,
    /// The ambience beds and the sixteenth of full each was last told to go to; -1 is one that
    /// has been forgotten rather than set.
    pub(crate) beds: [Sound; BEDS_MAX],
    pub(crate) bed_steps: [i32; BEDS_MAX],
    pub(crate) beds_started: bool,

    // ----- What the HUD shows. -----
    pub(crate) hit_marker: f32,
    pub(crate) kill_marker: f32,
    pub(crate) crit_marker: f32,
    /// Whether the crosshair is on something hostile.
    pub(crate) on_target: bool,
    /// The thing last hurt, whose health the HUD shows for a moment.
    pub(crate) focus: Option<Target>,
    pub(crate) focus_timer: f32,
    /// Points just won, rising beside the crosshair: the text and the seconds it has left.
    pub(crate) popups: Vec<(String, f32)>,
    pub(crate) tally: Tally,
    pub(crate) hurt: f32,
    pub(crate) shield_flash: f32,
    /// Where recent damage came from: bearing relative to the view, and seconds left.
    pub(crate) damage_from: Vec<(f32, f32)>,
    pub(crate) toast: String,
    pub(crate) toast_timer: f32,
    pub(crate) banner: String,
    pub(crate) banner_sub: String,
    pub(crate) banner_timer: f32,
    pub(crate) fps: f32,
}

pub(crate) fn flat(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_xyz(x, y, z)
}

/// Where an entity is, moved somewhere else with its rotation and scale kept.
pub(crate) fn moved(ctx: &Context<'_>, entity: Entity, to: Vec3) -> Transform {
    let mut transform = ctx.transform_of(entity).unwrap_or_default();
    transform.translation = to;
    transform
}

/// An angle wrapped into -pi to pi.
pub(crate) fn wrap(angle: f32) -> f32 {
    let turn = std::f32::consts::TAU;
    (angle + std::f32::consts::PI).rem_euclid(turn) - std::f32::consts::PI
}

impl Game {
    /// The mission being played. Every level's table is static, so this borrows nothing of the
    /// game and can be held across anything that changes it.
    pub(crate) fn level(&self) -> &'static Level {
        &LEVELS[self.level]
    }

    /// The last sector: the one whose door is the way out.
    pub(crate) fn last_sector(&self) -> usize {
        self.level().sectors.len() - 1
    }

    fn resolve(&mut self, ctx: &mut Context<'_>) {
        let level = self.level();
        let find = |ctx: &Context<'_>, name: &str| {
            ctx.find_entity(name).unwrap_or_else(|| {
                ctx.warn(format_args!("breachline: the scene has no `{name}`"));
                Entity::default()
            })
        };
        let many = |ctx: &Context<'_>, prefix: &str, count: usize| -> Vec<Entity> {
            (1..=count)
                .map(|n| find(ctx, &format!("{prefix}{n:02}")))
                .collect()
        };
        let numbered = |ctx: &Context<'_>, prefix: &str, count: usize| -> Vec<Entity> {
            (1..=count)
                .map(|n| find(ctx, &format!("{prefix}{n}")))
                .collect()
        };
        self.handles = Handles {
            camera: find(ctx, "Camera"),
            flashlight: find(ctx, "Flashlight"),
            muzzle: find(ctx, "MuzzleFlash"),
            guns: [
                find(ctx, "GunCarbine"),
                find(ctx, "GunScatter"),
                find(ctx, "GunLance"),
            ],
            doors: numbered(ctx, "Door", level.doors.len()),
            door_locked: numbered(ctx, "DoorLocked", level.doors.len()),
            door_open: numbered(ctx, "DoorOpen", level.doors.len()),
            warden: find(ctx, "Warden"),
            warden_shell: find(ctx, "WardenShell"),
            nodes: std::array::from_fn(|i| find(ctx, &format!("WardenNode{}", i + 1))),
            tracers: many(ctx, "Tracer", TRACERS),
            sparks: many(ctx, "FxSpark", SPARKS),
            booms: many(ctx, "FxBoom", BOOMS),
            boom_lights: numbered(ctx, "BoomLight", BOOM_LIGHTS),
            pickups: many(ctx, "Pickup", level.pickups.len()),
            crates: many(ctx, "Crate", level.crates.len()),
            barrels: many(ctx, "Barrel", level.barrels.len()),
            items: many(ctx, "Item", level.items.len()),
            targets: many(ctx, "Target", level.targets.len()),
        };

        self.targets.clear();
        self.machines.clear();
        for (kind, count) in level.pool.iter().enumerate() {
            for n in 1..=*count {
                let name = format!("{}{n:02}", KIND_NAMES[kind]);
                let root = find(ctx, &name);
                self.targets
                    .insert(root, Target::Machine(self.machines.len()));
                let eye = find(ctx, &format!("{name}{}", EYE_NAMES[kind]));
                // The parts only some kinds have: a head that turns, a body that can be taken
                // away, a sight that can be drawn out. A kind without one has a null entity
                // there, and setting a null entity's transform does nothing.
                let body = ctx.find_entity(&format!("{name}Body")).unwrap_or_default();
                self.machines.push(Machine {
                    root,
                    head: ctx.find_entity(&format!("{name}Head")).unwrap_or_default(),
                    eye,
                    eye_rest: ctx.local_transform_of(eye).unwrap_or_default(),
                    body,
                    body_rest: ctx.local_transform_of(body).unwrap_or_default(),
                    sight: ctx.find_entity(&format!("{name}Sight")).unwrap_or_default(),
                    kind,
                    ..Machine::default()
                });
            }
        }
        self.targets.insert(self.handles.warden, Target::Warden);
        for (index, node) in self.handles.nodes.iter().enumerate() {
            self.targets.insert(*node, Target::Node(index));
        }
        for (index, barrel) in self.handles.barrels.iter().enumerate() {
            self.targets.insert(*barrel, Target::Barrel(index));
        }
        for crate_ in &self.handles.crates {
            self.targets.insert(*crate_, Target::Crate);
        }
        // A level's targets are hostile as far as a shot is concerned: they are on the machines'
        // layer, they show in the focus bar, and they are what dev mode aims at.
        for (index, target) in self.handles.targets.iter().enumerate() {
            self.targets.insert(*target, Target::Objective(index));
        }

        self.bolts = many(ctx, "Bolt", BOLTS)
            .into_iter()
            .map(|entity| Bolt {
                entity,
                ..Bolt::default()
            })
            .collect();
        // Shells and the marks that warn of them go together: one pool, shared by whatever
        // bombards the level fields.
        self.shells = many(ctx, "Shell", SHELLS)
            .into_iter()
            .zip(many(ctx, "ShellMark", SHELLS))
            .map(|(entity, mark)| Shell {
                entity,
                mark,
                ..Shell::default()
            })
            .collect();
        self.drops = ["DropHealth", "DropAmmo"]
            .iter()
            .enumerate()
            .flat_map(|(kind, prefix)| {
                many(ctx, prefix, DROPS)
                    .into_iter()
                    .map(move |entity| Drop {
                        entity,
                        kind,
                        ..Drop::default()
                    })
            })
            .collect();
        self.tracer_timers = vec![0.0; TRACERS];
        self.boom_timers = vec![0.0; BOOM_LIGHTS];
        self.barrel_fuses = vec![0.0; level.barrels.len()];

        self.world_mask = ctx.layer_mask(&["default", "debris"]).0;
        self.shot_mask = ctx.layer_mask(&["default", "debris", "enemy"]).0;
        // The sky and the beds start over with the scene. Nothing has been applied and nothing
        // is playing: whatever the mission before this one had was stopped before it let go.
        self.weather_step = -1;
        self.pin_due = false;
        self.beds = [Sound::default(); BEDS_MAX];
        self.bed_steps = [-1; BEDS_MAX];
        self.beds_started = false;
        self.resolved = true;
    }

    pub(crate) fn sound(&self, ctx: &mut Context<'_>, name: &str, volume: f32) {
        let volume = volume * self.settings.volume;
        if volume > 0.001 {
            ctx.play_sound(&format!("sounds/{name}.wav"), volume);
        }
    }

    /// A sound from somewhere in the level: quieter the further off it is.
    pub(crate) fn sound_at(&self, ctx: &mut Context<'_>, name: &str, volume: f32, at: Vec3) {
        let distance = ctx.transform().translation.distance(at);
        self.sound(ctx, name, volume / (1.0 + distance * 0.09));
    }

    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.toast = text.into();
        self.toast_timer = 3.0;
    }

    pub(crate) fn announce(&mut self, title: impl Into<String>, sub: impl Into<String>) {
        self.banner = title.into();
        self.banner_sub = sub.into();
        self.banner_timer = 3.5;
    }

    pub(crate) fn eye(&self, ctx: &Context<'_>) -> Vec3 {
        ctx.transform().translation + Vec3::new(0.0, EYE_HEIGHT, 0.0)
    }

    pub(crate) fn view_direction(&self) -> Vec3 {
        let aim = self.pitch + self.kick.to_radians();
        Vec3::new(
            -self.yaw.sin() * aim.cos(),
            aim.sin(),
            -self.yaw.cos() * aim.cos(),
        )
    }

    // ----- Starting, stopping, saving ------------------------------------------------------

    /// Puts the level back as its table has it, and the player where it starts.
    pub(crate) fn reset_world(&mut self, ctx: &mut Context<'_>) {
        let level = self.level();
        self.park_transients(ctx);
        for index in 0..self.machines.len() {
            self.park_machine(ctx, index);
        }
        for (index, crate_) in self.handles.crates.clone().into_iter().enumerate() {
            let [x, y, z] = level.crates[index];
            ctx.set_transform_of(
                crate_,
                &Transform {
                    scale: Vec3::splat(0.8),
                    ..flat(x, y, z)
                },
            );
            ctx.set_velocity(crate_, Vec3::ZERO);
            ctx.set_angular_velocity(crate_, Vec3::ZERO);
        }
        self.taken = 0;
        self.burst = 0;
        self.items_taken = 0;
        self.consoles_done = 0;
        self.progress = vec![0; level.sectors.len()];
        self.waves = vec![0; level.sectors.len()];
        self.announced = 0;
        self.target_health = vec![level.target_health; level.targets.len()];
        self.hold_timer = 0.0;
        self.escape_left = 0.0;
        self.escaping = false;
        self.countdown_said = 0;
        self.console_near = None;
        self.console_timer = 0.0;
        self.place_barrels(ctx);
        self.place_pickups(ctx);
        self.place_items(ctx);
        self.place_targets(ctx);
        self.door_progress = vec![0.0; level.doors.len()];
        self.sector = 0;
        self.warden_phase = 0;
        self.warden_health = level.boss.as_ref().map_or(0.0, |boss| boss.health);
        self.node_health = [0.0; 4];
        self.warden_cycles = 0;
        self.enraged = false;
        self.beam_timer = BEAM_INTERVAL;
        self.beam_charge = 0.0;
        self.beam_left = 0.0;
        self.beam_drawn = false;
        self.place_doors(ctx);
        self.place_warden(ctx, 0.0);

        ctx.set_transform(&flat(level.start[0], level.start[1], level.start[2]));
        self.yaw = level.start[3].to_radians();
        self.pitch = 0.0;
        self.vertical_velocity = 0.0;
        self.drift = Vec3::ZERO;
        self.pad_guard = 0.0;
        self.kick = 0.0;
        self.spread = 0.0;
        self.cooldown = 0.0;
        self.reload_timer = 0.0;
        self.switch_timer = 0.0;
        self.melee_timer = 0.0;
        self.dash_timer = 0.0;
        self.dash_cooldown = 0.0;
        self.aim = 0.0;
        self.chain = 0;
        self.chain_timer = 0.0;
        self.popups.clear();
        self.focus = None;
        self.hurt = 0.0;
        self.shield_flash = 0.0;
        self.damage_from.clear();
        self.toast_timer = 0.0;
        self.banner_timer = 0.0;
    }

    pub(crate) fn resume(&mut self, ctx: &mut Context<'_>) {
        self.screen = Screen::Play;
        ctx.capture_mouse(true);
    }

    pub(crate) fn open_menu(&mut self, ctx: &mut Context<'_>, screen: Screen) {
        self.screen = screen;
        self.ui.reset(0);
        self.binding = None;
        self.duck_beds(ctx);
        ctx.capture_mouse(false);
    }

    /// Loads a save. The beds go first: a loop outlives the scene that started it, so the one
    /// the game is leaving would still be playing under the one it is loading.
    pub(crate) fn load_slot(&mut self, ctx: &mut Context<'_>, slot: &str) {
        self.stop_beds(ctx);
        ctx.load_game(slot);
    }

    pub(crate) fn return_to_main_menu(&mut self, ctx: &mut Context<'_>) {
        self.stop_beds(ctx);
        ctx.set_global("boot", BOOT_MENU);
        ctx.set_global("carry", 0.0);
        // The menu is always the first mission's ship: it is what the camera pans across.
        let first = self.scene_file(0);
        if self.level == 0 || !ctx.load_scene(&first) {
            ctx.reload_scene();
        }
    }

    /// Whether a slot holds a save this build can load. A save embeds its scene, so one written
    /// before the campaign names models and entities that are gone: it is an empty slot now,
    /// and saving over it is how it goes away.
    pub(crate) fn save_usable(ctx: &Context<'_>, slot: &str) -> bool {
        ctx.save_exists(slot)
            && ctx.save_peek(slot, "saved").unwrap_or(0.0) > 0.5
            && ctx.save_peek(slot, "format").unwrap_or(0.0) == SAVE_FORMAT
    }

    /// The slot with the newest save in it, if any holds one.
    pub(crate) fn latest_slot(&self, ctx: &Context<'_>) -> Option<&'static str> {
        SLOTS
            .iter()
            .filter(|slot| Self::save_usable(ctx, slot))
            .map(|slot| (*slot, ctx.save_peek(slot, "stamp").unwrap_or(0.0)))
            .filter(|(_, stamp)| *stamp > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(slot, _)| slot)
    }

    pub(crate) fn save_to(&mut self, ctx: &mut Context<'_>, slot: &str) {
        // Saves are ordered by a stamp rather than by the clock, which gameplay cannot read:
        // one more than the highest any slot holds.
        let newest = SLOTS
            .iter()
            .filter_map(|slot| ctx.save_peek(slot, "stamp"))
            .fold(0.0, f64::max);
        self.store(ctx, newest + 1.0);
        self.rest_eyes(ctx);
        ctx.save_game(slot);
    }

    /// Writes what a save must hold into globals. Called just before `save_game`. Which level
    /// it is needs nothing: the save embeds the scene, and the scene names `level`.
    fn store(&self, ctx: &mut Context<'_>, stamp: f64) {
        let bits = |flags: &[bool]| {
            flags
                .iter()
                .enumerate()
                .fold(0u32, |all, (i, on)| all | (u32::from(*on) << i))
        };
        let numbers = [
            ("saved", 1.0),
            ("format", SAVE_FORMAT),
            ("stamp", stamp),
            ("sector", self.sector as f64),
            ("health", f64::from(self.health)),
            ("shield", f64::from(self.shield)),
            ("score", f64::from(self.score)),
            ("kills", f64::from(self.kills)),
            ("shots", f64::from(self.shots)),
            ("hits", f64::from(self.hits)),
            ("time", f64::from(self.time)),
            ("yaw", f64::from(self.yaw)),
            ("pitch", f64::from(self.pitch)),
            ("weapon", self.weapon as f64),
            ("owned", f64::from(bits(&self.owned))),
            ("flashlight", f64::from(u8::from(self.flashlight_on))),
            ("taken", f64::from(self.taken)),
            ("burst", f64::from(self.burst)),
            ("items_taken", f64::from(self.items_taken)),
            ("consoles_done", f64::from(self.consoles_done)),
            ("announced", f64::from(self.announced)),
            ("hold_timer", f64::from(self.hold_timer)),
            ("escape_left", f64::from(self.escape_left)),
            ("escaping", f64::from(u8::from(self.escaping))),
            ("warden_phase", f64::from(self.warden_phase)),
            ("warden_health", f64::from(self.warden_health)),
            ("warden_timer", f64::from(self.warden_timer)),
            ("warden_cycles", f64::from(self.warden_cycles)),
            ("sector_time", f64::from(self.sector_time)),
            ("crits", f64::from(self.crits)),
            ("best_chain", f64::from(self.best_chain)),
        ];
        for (name, value) in numbers {
            ctx.set_global(name, value);
        }
        for slot in 0..3 {
            ctx.set_global(&format!("mag{slot}"), f64::from(self.mag[slot]));
            ctx.set_global(&format!("reserve{slot}"), f64::from(self.reserve[slot]));
        }
        for (index, health) in self.node_health.iter().enumerate() {
            ctx.set_global(&format!("node{index}"), f64::from(*health));
        }
        for (sector, done) in self.progress.iter().enumerate() {
            ctx.set_global(&format!("progress{sector}"), f64::from(*done));
            ctx.set_global(&format!("waves{sector}"), f64::from(self.waves[sector]));
        }
        for (index, health) in self.target_health.iter().enumerate() {
            ctx.set_global(&format!("target{index:02}"), f64::from(*health));
        }
        for (index, machine) in self.machines.iter().enumerate() {
            let health = if machine.alive { machine.health } else { 0.0 };
            ctx.set_global(&format!("machine{index:02}"), f64::from(health));
            ctx.set_global(&format!("machine{index:02}_sector"), machine.sector as f64);
            ctx.set_global(
                &format!("machine{index:02}_ground"),
                f64::from(machine.ground),
            );
        }
    }

    /// Reads a loaded save's globals back. Where things are needs nothing: the engine saved it.
    fn restore(&mut self, ctx: &mut Context<'_>) {
        let level = self.level();
        let g = |ctx: &Context<'_>, name: &str| ctx.global(name);
        self.running = true;
        self.sector = (g(ctx, "sector") as usize).min(self.last_sector());
        self.health = g(ctx, "health") as f32;
        self.shield = g(ctx, "shield") as f32;
        self.score = g(ctx, "score") as u32;
        self.kills = g(ctx, "kills") as u32;
        self.shots = g(ctx, "shots") as u32;
        self.hits = g(ctx, "hits") as u32;
        self.time = g(ctx, "time") as f32;
        self.yaw = g(ctx, "yaw") as f32;
        self.pitch = g(ctx, "pitch") as f32;
        self.weapon = (g(ctx, "weapon") as usize).min(2);
        let owned = g(ctx, "owned") as u32;
        self.owned = std::array::from_fn(|i| owned & (1 << i) != 0);
        self.flashlight_on = g(ctx, "flashlight") > 0.5;
        self.taken = g(ctx, "taken") as u32;
        self.burst = g(ctx, "burst") as u32;
        self.items_taken = g(ctx, "items_taken") as u32;
        self.consoles_done = g(ctx, "consoles_done") as u32;
        self.announced = g(ctx, "announced") as u32;
        self.hold_timer = g(ctx, "hold_timer") as f32;
        self.escape_left = g(ctx, "escape_left") as f32;
        self.escaping = g(ctx, "escaping") > 0.5;
        self.countdown_said = self.escape_left.ceil().max(0.0) as u32;
        self.warden_phase = g(ctx, "warden_phase") as u32;
        self.warden_health = g(ctx, "warden_health") as f32;
        self.warden_timer = g(ctx, "warden_timer") as f32;
        self.sector_time = g(ctx, "sector_time") as f32;
        // Saves from before these were kept read as zero, which is what they would have been.
        self.warden_cycles = g(ctx, "warden_cycles") as u32;
        self.crits = g(ctx, "crits") as u32;
        self.best_chain = g(ctx, "best_chain") as u32;
        for slot in 0..3 {
            self.mag[slot] = g(ctx, &format!("mag{slot}")) as i32;
            self.reserve[slot] = g(ctx, &format!("reserve{slot}")) as i32;
        }
        for index in 0..4 {
            self.node_health[index] = g(ctx, &format!("node{index}")) as f32;
        }
        self.progress = (0..level.sectors.len())
            .map(|sector| g(ctx, &format!("progress{sector}")) as u32)
            .collect();
        self.waves = (0..level.sectors.len())
            .map(|sector| g(ctx, &format!("waves{sector}")) as u32)
            .collect();
        self.target_health = (0..level.targets.len())
            .map(|index| g(ctx, &format!("target{index:02}")) as f32)
            .collect();
        for index in 0..self.machines.len() {
            let health = g(ctx, &format!("machine{index:02}")) as f32;
            let sector = g(ctx, &format!("machine{index:02}_sector")) as usize;
            let ground = g(ctx, &format!("machine{index:02}_ground")) as f32;
            let machine = &mut self.machines[index];
            machine.alive = health > 0.0;
            machine.health = health;
            machine.sector = sector.min(level.sectors.len() - 1);
            machine.ground = ground;
            machine.awake = false;
            machine.cooldown = 1.0 + index as f32 * 0.13 % 1.0;
            machine.windup = 0.0;
            machine.retreat = 0.0;
            machine.unseen = 0.0;
            // A stalker that was out in the open when the game was saved comes back hidden:
            // the save keeps where it is, not what it was in the middle of.
            machine.cloaked = machine.kind == STALKER;
            if let Some(at) = ctx.transform_of(machine.root) {
                machine.home = at.translation;
            }
        }
        // Doors behind the player are open; nothing was in flight that is worth keeping.
        self.door_progress = (0..level.doors.len())
            .map(|door| f32::from(u8::from(door < self.sector || self.escaping)))
            .collect();
        self.console_near = None;
        self.console_timer = 0.0;
        self.drift = Vec3::ZERO;
        self.since_hit = SHIELD_DELAY;
        // The boss's clocks are not saved: a fight that is loaded into starts them again, so
        // that its first ring is warned of like any other and not fired the moment the game is.
        self.warden_attack = 2.5;
        self.warden_ring = 6.0;
        self.warden_echo = 0.0;
        self.warden_warned = false;
        self.beam_timer = BEAM_INTERVAL;
        self.beam_charge = 0.0;
        self.beam_left = 0.0;
        self.beam_drawn = false;
        self.beam_said = false;
        // Its rage is not a clock but a share of its health, so it is worked out rather than
        // read back: a boss loaded into at a tenth of its health is as angry as it was.
        self.enraged = self.overmind() && self.warden_health <= self.boss_health() * ENRAGE_SHARE;
        self.park_transients(ctx);
        self.place_doors(ctx);
        self.place_items(ctx);
        self.place_targets(ctx);
    }
}

impl Behaviour for Game {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        // Which mission this is comes before everything: it is what says how many doors to
        // look for, how many machines are in the pool, and where any of it starts.
        self.level = (ctx.global("level") as usize).min(LEVELS.len() - 1);
        self.resolve(ctx);
        self.dev = ctx.global("dev_mode") > 0.5;
        // A load brings back the save's own rendering settings with its scene, and makes this
        // component anew; either way the player's settings go back on top.
        self.settings = Settings::load(ctx);
        self.settings.apply_graphics(ctx);
        self.settings.apply_window_size(ctx);
        self.window_height = ctx.resolution().1;
        if ctx.global("saved") > 0.5 {
            self.restore(ctx);
            self.start_beds(ctx);
            self.resume(ctx);
            self.say("Game loaded");
        } else {
            // A fresh scene, either because the game has just started or because this
            // component asked for one. `boot` is a global no scene names, so it is the one
            // thing a reload or a load of another level leaves alone: it says what it was for.
            self.reset_world(ctx);
            let boot = ctx.global("boot");
            ctx.set_global("boot", BOOT_MENU);
            if boot == BOOT_NEW_GAME {
                self.begin_run(ctx);
            } else {
                ctx.set_global("carry", 0.0);
                self.open_menu(ctx, Screen::Main);
            }
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.resolved {
            self.on_begin_play(ctx);
        }
        self.clock += dt;
        if dt > 0.0 {
            self.fps += (1.0 / dt - self.fps) * 0.05;
        }
        // The render target is a height, and the scale that reaches it depends on the window.
        let height = ctx.resolution().1;
        if height != self.window_height {
            self.window_height = height;
            self.settings.apply_render_target(ctx);
        }
        // Once more, a frame after the graphics were applied: see `render_target_due`.
        if self.settings.render_target_due {
            self.settings.render_target_due = false;
            self.settings.apply_render_target(ctx);
        }

        if self.screen == Screen::Play {
            self.play(ctx, dt);
        } else {
            self.place_view(ctx, dt);
            self.run_menu(ctx, dt);
        }
        if self.ui.clicked {
            self.sound(ctx, "click", 0.5);
        } else if self.ui.hovered {
            self.sound(ctx, "hover", 0.35);
        }
        self.ui.clicked = false;
        self.ui.hovered = false;
    }
}

impl Game {
    fn play(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.key_pressed(Key::Escape) {
            self.open_menu(ctx, Screen::Pause);
            return;
        }
        self.time += dt;
        self.sector_time += dt;
        // Before the walk, so that the wind the player leans into is this tick's and not the
        // one before it.
        self.run_weather(ctx, dt);
        self.look_and_move(ctx, dt);
        self.run_weapon(ctx, dt);
        self.run_melee(ctx, dt);
        self.run_world(ctx, dt);
        self.run_objectives(ctx, dt);
        self.run_drops(ctx, dt);
        self.run_machines(ctx, dt);
        self.run_shells(ctx, dt);
        self.run_warden(ctx, dt);
        self.run_bolts(ctx, dt);
        self.run_effects(ctx, dt);
        self.run_shield(ctx, dt);
        self.place_view(ctx, dt);
        self.draw_hud(ctx, dt);

        if self.health <= 0.0 && self.screen == Screen::Play {
            self.health = 0.0;
            self.sound(ctx, "lose", 0.8);
            self.open_menu(ctx, Screen::Dead);
        }
    }

    fn run_shield(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let before = self.since_hit;
        self.since_hit += dt;
        if self.since_hit >= SHIELD_DELAY {
            // The moment it starts to come back is worth hearing: it is safe to push again.
            if before < SHIELD_DELAY && self.shield < MAX_SHIELD {
                self.sound(ctx, "recharge", 0.5);
            }
            self.shield = (self.shield + SHIELD_RATE * dt).min(MAX_SHIELD);
        }
    }

    /// Gives the camera a field of view, if it is not the one it has.
    fn set_fov(&mut self, ctx: &mut Context<'_>, degrees: f32) {
        if (degrees - self.fov_now).abs() > 0.01 {
            self.fov_now = degrees;
            ctx.set_field(
                self.handles.camera,
                "Camera",
                "fov_degrees",
                Value::F32(degrees),
            );
        }
    }

    /// Whether the lance's scope is at the eye: the gun is out of the picture and the HUD draws
    /// the scope instead.
    pub(crate) fn scoped(&self) -> bool {
        WEAPONS[self.weapon].zoom < 0.5 && self.aim > 0.7
    }

    /// Puts the camera, the gun in hand, the muzzle flash and the flashlight where they go.
    /// Behind a menu with no mission running, the camera pans across where the level starts.
    fn place_view(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.running {
            let handles = &self.handles;
            let pan = (self.clock * 0.12).sin() * 0.7;
            ctx.transform_mut().rotation = Quat::from_rotation_y(pan);
            ctx.set_local_transform_of(handles.camera, &flat(0.0, EYE_HEIGHT, 0.0));
            for gun in handles.guns {
                ctx.set_local_transform_of(gun, &flat(0.0, -100.0, 0.0));
            }
            ctx.set_local_transform_of(handles.flashlight, &flat(-0.22, -0.05, -0.3));
            ctx.set_local_transform_of(handles.muzzle, &flat(0.0, -100.0, 0.0));
            self.set_fov(ctx, self.settings.fov);
            return;
        }

        // The view widens with speed and narrows down the sights, and eases between the two.
        let zoom = 1.0 - self.aim * (1.0 - WEAPONS[self.weapon].zoom);
        let mut wanted = self.settings.fov * zoom;
        if self.dash_timer > 0.0 {
            wanted += DASH_FOV;
        } else if self.sprinting {
            wanted += SPRINT_FOV;
        }
        let fov = if self.fov_now <= 0.0 {
            wanted
        } else {
            self.fov_now + (wanted - self.fov_now) * (dt * 12.0).min(1.0)
        };
        self.set_fov(ctx, fov);

        // The head rocks with the walk and dips on a landing, unless the player would rather
        // not - and never where there is no deck to walk on.
        let pace = Vec3::new(self.velocity.x, 0.0, self.velocity.z).length();
        let footed = self.level().movement != Movement::ZeroG;
        let rock = if self.settings.view_bob && self.grounded && footed {
            (pace / WALK_SPEED).min(1.5) * (1.0 - self.aim * 0.7)
        } else {
            0.0
        };
        let dip = if self.settings.view_bob && footed {
            self.land_dip
        } else {
            0.0
        };
        let bob = Vec2::new(self.stride.cos(), (self.stride * 2.0).sin()) * rock;
        // A blast shakes the picture, not the aim: shots go where the crosshair is.
        let tremor = Quat::from_rotation_x((self.clock * 53.0).sin() * self.shake * 0.02)
            * Quat::from_rotation_z((self.clock * 41.0).sin() * self.shake * 0.025);
        let view = Transform {
            rotation: Quat::from_rotation_x(self.pitch + self.kick.to_radians()) * tremor,
            ..flat(bob.x * 0.012, EYE_HEIGHT + bob.y * 0.02 - dip, 0.0)
        };
        let handles = &self.handles;
        ctx.set_local_transform_of(handles.camera, &view);

        self.flash_timer = (self.flash_timer - dt).max(0.0);
        // The gun drops out of view to switch and reload, comes to the eye to aim, rocks with
        // the walk, trails a turn of the head, jumps with a shot and swings with a strike.
        let lowered = if self.switch_timer > 0.0 || self.reload_timer > 0.0 {
            0.22
        } else {
            0.0
        };
        let sights = self.aim * self.aim * (3.0 - 2.0 * self.aim);
        let loose = 1.0 - sights * 0.75;
        let swing = if self.melee_timer > 0.0 {
            ((1.0 - self.melee_timer / MELEE_SECONDS) * std::f32::consts::PI).sin()
        } else {
            0.0
        };
        let hip = Vec3::new(0.2, -0.19, -0.62);
        let eye = Vec3::new(0.0, -0.105, -0.5);
        let at = hip.lerp(eye, sights)
            + Vec3::new(
                (bob.x * 0.007 + self.sway.x) * loose - swing * 0.14,
                (bob.y * 0.006 + self.sway.y) * loose - lowered - dip * 0.5,
                self.kick * 0.012 - swing * 0.3,
            );
        let hidden = self.scoped();
        for (index, gun) in handles.guns.iter().enumerate() {
            let held = if index == self.weapon && !hidden {
                Transform {
                    rotation: Quat::from_rotation_y(swing * 0.9)
                        * Quat::from_rotation_x(
                            self.kick.to_radians() * 0.6 - lowered * 1.6 - swing * 0.35,
                        ),
                    ..flat(at.x, at.y, at.z)
                }
            } else {
                flat(0.0, -100.0, 0.0)
            };
            ctx.set_local_transform_of(*gun, &held);
        }
        let flash_y = if self.flash_timer > 0.0 {
            at.y + 0.07
        } else {
            -100.0
        };
        ctx.set_local_transform_of(handles.muzzle, &flat(at.x - 0.03, flash_y, -1.0));
        let light_y = if self.flashlight_on { -0.05 } else { -100.0 };
        ctx.set_local_transform_of(handles.flashlight, &flat(-0.22, light_y, -0.3));
    }
}

ackee::module!("breachline_rust", [Game]);
