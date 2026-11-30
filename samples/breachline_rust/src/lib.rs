//! Breachline: a first-person shooter aboard the freighter *Halcyon Drift*.
//!
//! You board at the docking ring and fight the ship's machines sector by sector to the
//! reactor, where the Warden that runs them lives. Clear a sector and its door console
//! unlocks; open the door and the game checkpoints. Kill the Warden and leave by the pod.
//!
//! The whole game is this one component, on the `Player` entity (because `move_character`
//! moves the entity the component is on). Everything else in the scene is plain data, in the
//! scene from the start and parked below the deck when not in play: see
//! `scripts/make_breachline_level.py`, which writes the scene and `layout.rs` together.
//!
//! What a save must hold is written into globals just before saving (`store`) and read back
//! on begin play (`restore`); the engine saves where every entity is. Globals are also what
//! `save_peek` can read out of a slot without loading it, which is how the slot list shows
//! what each save is, and how `Continue` finds the newest.
//!
//! Defaults: WASD, mouse to look (arrows too), Space jump, Shift sprint, Mouse 1 or Left Ctrl
//! fire, R reload, E interact, F flashlight, 1 2 3 and Q for weapons, Esc to pause. All of
//! them but Esc can be changed in the options menu.

use std::collections::HashMap;

use ackee::prelude::*;

mod combat;
mod hud;
mod layout;
mod menus;
mod settings;
mod tests;
mod tuning;
mod ui;
mod world;

use combat::{Bolt, Machine, Target};
use layout::*;
use settings::{Action, Settings};
use tuning::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Screen {
    #[default]
    Main,
    Play,
    Pause,
    Options,
    Slots,
    Dead,
    Won,
}

/// What the `boot` global says a fresh scene is for.
const BOOT_MENU: f64 = 0.0;
const BOOT_NEW_GAME: f64 = 1.0;
/// A global that turns dev mode on like the scene's `dev_mode`, for tests: see `on_begin_play`.
pub(crate) const DEV_REPLAY: &str = "dev_replay";

pub(crate) const SLOTS: [&str; 4] = ["slot1", "slot2", "slot3", "checkpoint"];
pub(crate) const CHECKPOINT: usize = 3;

/// Everything in the scene the game moves, found by name once.
#[derive(Debug, Default)]
pub(crate) struct Handles {
    pub camera: Entity,
    pub flashlight: Entity,
    pub muzzle: Entity,
    pub guns: [Entity; 3],
    pub doors: [Entity; 5],
    pub door_locked: [Entity; 5],
    pub door_open: [Entity; 5],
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
}

#[derive(Component, Debug, Default)]
pub struct Game {
    pub(crate) resolved: bool,
    /// The scene's `dev_mode` global: shots aim themselves and nothing hurts, so that a replay,
    /// which is keys alone and cannot aim, can play. The scene that ships has it off.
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
    /// Whether a game is in progress behind the menus.
    pub(crate) running: bool,
    /// The sector being fought, 0 to 4.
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
    /// Bit per pickup taken, bit per barrel burst.
    pub(crate) taken: u32,
    pub(crate) burst: u32,
    pub(crate) machines: Vec<Machine>,
    /// 0 asleep, 1 shielded by its nodes, 2 core open, 3 dead.
    pub(crate) warden_phase: u32,
    pub(crate) warden_health: f32,
    pub(crate) warden_timer: f32,
    pub(crate) node_health: [f32; 4],

    // ----- Moment to moment: not saved. -----
    pub(crate) vertical_velocity: f32,
    pub(crate) grounded: bool,
    pub(crate) sprinting: bool,
    pub(crate) spread: f32,
    pub(crate) kick: f32,
    pub(crate) cooldown: f32,
    pub(crate) reload_timer: f32,
    pub(crate) switch_timer: f32,
    pub(crate) flash_timer: f32,
    pub(crate) since_hit: f32,
    pub(crate) sector_time: f32,
    pub(crate) door_progress: [f32; 5],
    pub(crate) bolts: Vec<Bolt>,
    pub(crate) tracer_timers: Vec<f32>,
    pub(crate) next_tracer: usize,
    pub(crate) next_spark: usize,
    pub(crate) next_boom: usize,
    pub(crate) boom_timers: Vec<f32>,
    pub(crate) barrel_fuses: Vec<f32>,
    pub(crate) warden_attack: f32,
    pub(crate) warden_ring: f32,
    pub(crate) warden_spin: f32,

    // ----- What the HUD shows. -----
    pub(crate) hit_marker: f32,
    pub(crate) kill_marker: f32,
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
    fn resolve(&mut self, ctx: &mut Context<'_>) {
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
        let five = |ctx: &Context<'_>, prefix: &str| -> [Entity; 5] {
            std::array::from_fn(|i| find(ctx, &format!("{prefix}{}", i + 1)))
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
            doors: five(ctx, "Door"),
            door_locked: five(ctx, "DoorLocked"),
            door_open: five(ctx, "DoorOpen"),
            warden: find(ctx, "Warden"),
            warden_shell: find(ctx, "WardenShell"),
            nodes: std::array::from_fn(|i| find(ctx, &format!("WardenNode{}", i + 1))),
            tracers: many(ctx, "Tracer", TRACERS),
            sparks: many(ctx, "FxSpark", SPARKS),
            booms: many(ctx, "FxBoom", BOOMS),
            boom_lights: (1..=BOOM_LIGHTS)
                .map(|n| find(ctx, &format!("BoomLight{n}")))
                .collect(),
            pickups: many(ctx, "Pickup", PICKUPS.len()),
            crates: many(ctx, "Crate", CRATES.len()),
            barrels: many(ctx, "Barrel", BARRELS.len()),
        };

        self.targets.clear();
        self.machines.clear();
        for (kind, count) in POOL.iter().enumerate() {
            for n in 1..=*count {
                let name = format!("{}{n:02}", KIND_NAMES[kind]);
                let root = find(ctx, &name);
                self.targets
                    .insert(root, Target::Machine(self.machines.len()));
                self.machines.push(Machine {
                    root,
                    head: ctx.find_entity(&format!("{name}Head")).unwrap_or_default(),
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

        self.bolts = many(ctx, "Bolt", BOLTS)
            .into_iter()
            .map(|entity| Bolt {
                entity,
                ..Bolt::default()
            })
            .collect();
        self.tracer_timers = vec![0.0; TRACERS];
        self.boom_timers = vec![0.0; BOOM_LIGHTS];
        self.barrel_fuses = vec![0.0; BARRELS.len()];

        self.world_mask = ctx.layer_mask(&["default", "debris"]).0;
        self.shot_mask = ctx.layer_mask(&["default", "debris", "enemy"]).0;
        self.resolved = true;
    }

    pub(crate) fn sound(&self, ctx: &mut Context<'_>, name: &str, volume: f32) {
        let volume = volume * self.settings.volume;
        if volume > 0.001 {
            ctx.play_sound(&format!("sounds/{name}.wav"), volume);
        }
    }

    /// A sound from somewhere in the ship: quieter the further off it is.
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

    /// Puts the ship back as it was before anyone boarded, and the player at the airlock.
    pub(crate) fn reset_world(&mut self, ctx: &mut Context<'_>) {
        self.park_transients(ctx);
        for index in 0..self.machines.len() {
            self.park_machine(ctx, index);
        }
        for (index, crate_) in self.handles.crates.clone().into_iter().enumerate() {
            let [x, z] = CRATES[index];
            ctx.set_transform_of(
                crate_,
                &Transform {
                    scale: Vec3::splat(0.8),
                    ..flat(x, 0.4, z)
                },
            );
            ctx.set_velocity(crate_, Vec3::ZERO);
            ctx.set_angular_velocity(crate_, Vec3::ZERO);
        }
        self.taken = 0;
        self.burst = 0;
        self.place_barrels(ctx);
        self.place_pickups(ctx);
        self.door_progress = [0.0; 5];
        self.sector = 0;
        self.warden_phase = 0;
        self.warden_health = WARDEN_HEALTH;
        self.node_health = [0.0; 4];
        self.place_doors(ctx);
        self.place_warden(ctx, 0.0);

        ctx.set_transform(&flat(START[0], START[1], START[2]));
        self.yaw = 0.0;
        self.pitch = 0.0;
        self.vertical_velocity = 0.0;
        self.kick = 0.0;
        self.spread = 0.0;
        self.cooldown = 0.0;
        self.reload_timer = 0.0;
        self.switch_timer = 0.0;
        self.hurt = 0.0;
        self.shield_flash = 0.0;
        self.damage_from.clear();
        self.toast_timer = 0.0;
        self.banner_timer = 0.0;
    }

    /// A new game starts from the ship as its scene file has it: the engine puts the scene
    /// back, this component with it, and `begin_run` is what the new one does on finding out
    /// why. Putting the ship back by hand would mean knowing everything a fight can disturb.
    pub(crate) fn new_game(&mut self, ctx: &mut Context<'_>) {
        ctx.set_global("boot", BOOT_NEW_GAME);
        ctx.reload_scene();
    }

    fn begin_run(&mut self, ctx: &mut Context<'_>) {
        self.running = true;
        self.health = MAX_HEALTH;
        self.shield = MAX_SHIELD;
        self.set_vitals(ctx);
        self.score = 0;
        self.kills = 0;
        self.shots = 0;
        self.hits = 0;
        self.time = 0.0;
        self.weapon = 0;
        self.owned = [true, false, false];
        self.mag = [WEAPONS[0].magazine, 0, 0];
        self.reserve = [WEAPONS[0].reserve, 0, 0];
        self.flashlight_on = true;
        self.since_hit = SHIELD_DELAY;
        self.enter_sector(ctx, 0);
        self.resume(ctx);
        self.announce("BREACHLINE", "Board the Halcyon Drift. Reach the reactor.");
    }

    pub(crate) fn resume(&mut self, ctx: &mut Context<'_>) {
        self.screen = Screen::Play;
        ctx.capture_mouse(true);
    }

    pub(crate) fn open_menu(&mut self, ctx: &mut Context<'_>, screen: Screen) {
        self.screen = screen;
        self.ui.reset(0);
        self.binding = None;
        ctx.capture_mouse(false);
    }

    pub(crate) fn return_to_main_menu(&mut self, ctx: &mut Context<'_>) {
        ctx.set_global("boot", BOOT_MENU);
        ctx.reload_scene();
    }

    /// The slot with the newest save in it, if any holds one.
    pub(crate) fn latest_slot(&self, ctx: &Context<'_>) -> Option<&'static str> {
        SLOTS
            .iter()
            .filter(|slot| ctx.save_exists(slot))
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
        ctx.save_game(slot);
    }

    /// Writes what a save must hold into globals. Called just before `save_game`.
    fn store(&self, ctx: &mut Context<'_>, stamp: f64) {
        let bits = |flags: &[bool]| {
            flags
                .iter()
                .enumerate()
                .fold(0u32, |all, (i, on)| all | (u32::from(*on) << i))
        };
        let numbers = [
            ("saved", 1.0),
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
            ("warden_phase", f64::from(self.warden_phase)),
            ("warden_health", f64::from(self.warden_health)),
            ("warden_timer", f64::from(self.warden_timer)),
            ("sector_time", f64::from(self.sector_time)),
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
        for (index, machine) in self.machines.iter().enumerate() {
            let health = if machine.alive { machine.health } else { 0.0 };
            ctx.set_global(&format!("machine{index:02}"), f64::from(health));
            ctx.set_global(&format!("machine{index:02}_sector"), machine.sector as f64);
        }
    }

    /// Reads a loaded save's globals back. Where things are needs nothing: the engine saved it.
    fn restore(&mut self, ctx: &mut Context<'_>) {
        let g = |ctx: &Context<'_>, name: &str| ctx.global(name);
        self.running = true;
        self.sector = (g(ctx, "sector") as usize).min(SECTORS.len() - 1);
        self.health = g(ctx, "health") as f32;
        self.shield = g(ctx, "shield") as f32;
        self.set_vitals(ctx);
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
        self.warden_phase = g(ctx, "warden_phase") as u32;
        self.warden_health = g(ctx, "warden_health") as f32;
        self.warden_timer = g(ctx, "warden_timer") as f32;
        self.sector_time = g(ctx, "sector_time") as f32;
        for slot in 0..3 {
            self.mag[slot] = g(ctx, &format!("mag{slot}")) as i32;
            self.reserve[slot] = g(ctx, &format!("reserve{slot}")) as i32;
        }
        for (index, health) in self.node_health.iter_mut().enumerate() {
            *health = g(ctx, &format!("node{index}")) as f32;
        }
        for index in 0..self.machines.len() {
            let health = g(ctx, &format!("machine{index:02}")) as f32;
            let sector = g(ctx, &format!("machine{index:02}_sector")) as usize;
            let machine = &mut self.machines[index];
            machine.alive = health > 0.0;
            machine.health = health;
            machine.sector = sector.min(SECTORS.len() - 1);
            machine.awake = false;
            machine.cooldown = 1.0 + index as f32 * 0.13 % 1.0;
            if let Some(at) = ctx.transform_of(machine.root) {
                machine.home = at.translation;
            }
        }
        // Doors behind the player are open; nothing was in flight that is worth keeping.
        for door in 0..5 {
            self.door_progress[door] = if door < self.sector { 1.0 } else { 0.0 };
        }
        self.since_hit = SHIELD_DELAY;
        self.park_transients(ctx);
        self.place_doors(ctx);
    }
}

impl Behaviour for Game {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        self.resolve(ctx);
        // `dev_replay` does the same for a test that plays a replay against the scene that
        // ships: the scene does not name it, so New Game's reload carries it over.
        self.dev = ctx.global("dev_mode") > 0.5 || ctx.global(DEV_REPLAY) > 0.5;
        // A load brings back the save's own rendering settings with its scene, and makes this
        // component anew; either way the player's settings go back on top.
        self.settings = Settings::load(ctx);
        self.settings.apply_graphics(ctx);
        self.settings.apply_window_size(ctx);
        self.window_height = ctx.resolution().1;
        if ctx.global("saved") > 0.5 {
            self.restore(ctx);
            self.resume(ctx);
            self.say("Game loaded");
        } else {
            // A fresh scene, either because the game has just started or because this
            // component asked for one. `boot` is a global the scene does not name, so it is
            // the one thing a reload leaves alone: it says what the reload was for.
            self.reset_world(ctx);
            let boot = ctx.global("boot");
            ctx.set_global("boot", BOOT_MENU);
            if boot == BOOT_NEW_GAME {
                self.begin_run(ctx);
            } else {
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
        self.pull_vitals(ctx);
        self.look_and_move(ctx, dt);
        self.run_weapon(ctx, dt);
        self.run_world(ctx, dt);
        self.run_machines(ctx, dt);
        self.run_warden(ctx, dt);
        self.run_bolts(ctx, dt);
        self.run_effects(ctx, dt);
        self.run_shield(dt);
        self.place_view(ctx, dt);
        self.draw_hud(ctx, dt);

        if self.health <= 0.0 && self.screen == Screen::Play {
            self.health = 0.0;
            self.sound(ctx, "lose", 0.8);
            self.open_menu(ctx, Screen::Dead);
        }
        self.push_vitals(ctx);
    }

    /// Health and shield are the player's attributes (Phase 54b), declared on the Player in the
    /// level: the engine holds them, saves their bases and replicates them. The fields are
    /// what a frame works on, read from the attributes as it starts. Damage and healing change
    /// them through gameplay effects (`effects/hit.effect.ron`, `effects/medkit.effect.ron`),
    /// read back at once; the shield's recharge is written back as the frame ends.
    pub(crate) fn pull_vitals(&mut self, ctx: &Context<'_>) {
        let me = ctx.entity();
        if let Some(health) = ctx.attribute(me, "health") {
            self.health = health;
        }
        if let Some(shield) = ctx.attribute(me, "shield") {
            self.shield = shield;
        }
    }

    /// Puts health and shield where a new run or a loaded save starts them: not damage or
    /// healing, which go through effects, but the attributes' starting values.
    pub(crate) fn set_vitals(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.set_attribute_base(me, "health", self.health);
        self.push_vitals(ctx);
    }

    /// The shield's recharge, written back as the frame ends, and the tag it gives.
    pub(crate) fn push_vitals(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.set_attribute_base(me, "shield", self.shield);
        // A shield that is up is a tag other code can ask about.
        if self.shield > 0.0 {
            ctx.add_tag(me, "Status.Shielded");
        } else {
            ctx.remove_tag(me, "Status.Shielded");
        }
    }

    fn run_shield(&mut self, dt: f32) {
        self.since_hit += dt;
        if self.since_hit >= SHIELD_DELAY {
            self.shield = (self.shield + SHIELD_RATE * dt).min(MAX_SHIELD);
        }
    }

    fn look_and_move(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let mouse = ctx.mouse_delta();
        let turn = LOOK_RADIANS * self.settings.sensitivity;
        let keys = |ctx: &Context<'_>, negative: Key, positive: Key| {
            f32::from(u8::from(ctx.key_down(positive)))
                - f32::from(u8::from(ctx.key_down(negative)))
        };
        self.yaw -= mouse.x * turn + keys(ctx, Key::Left, Key::Right) * KEY_LOOK_SPEED * dt;
        self.yaw = wrap(self.yaw);
        let up = if self.settings.invert_y { 1.0 } else { -1.0 };
        self.pitch += mouse.y * turn * up + keys(ctx, Key::Down, Key::Up) * KEY_LOOK_SPEED * dt;
        self.pitch = self.pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT);

        let held = |action: Action| f32::from(u8::from(self.settings.down(ctx, action)));
        let ahead = held(Action::Forward) - held(Action::Back);
        let across = held(Action::Right) - held(Action::Left);
        let forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos());
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let mut direction = forward * ahead + right * across;
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }
        self.sprinting =
            self.settings.down(ctx, Action::Sprint) && ahead > 0.0 && self.reload_timer <= 0.0;
        let speed = if self.sprinting {
            SPRINT_SPEED
        } else {
            WALK_SPEED
        };

        self.vertical_velocity -= GRAVITY * dt;
        if self.grounded && self.settings.pressed(ctx, Action::Jump) {
            self.vertical_velocity = JUMP_SPEED;
        }
        let desired = direction * (speed * dt) + Vec3::new(0.0, self.vertical_velocity * dt, 0.0);
        if let Some(movement) = ctx.move_character(desired, dt) {
            self.grounded = movement.grounded;
            if self.grounded && self.vertical_velocity < 0.0 {
                self.vertical_velocity = -1.0;
            }
        }
        ctx.transform_mut().rotation = Quat::from_rotation_y(self.yaw);
        // Nothing should get a player out of the ship, but a fall must not be forever.
        if ctx.transform().translation.y < -8.0 {
            let sector = &SECTORS[self.sector];
            ctx.set_transform(&flat(0.0, 1.0, sector.z0 - 2.0));
            self.vertical_velocity = 0.0;
        }

        let weapon = &WEAPONS[self.weapon];
        let mut rest = weapon.spread_rest;
        if !self.grounded {
            rest += 2.0;
        } else if self.sprinting {
            rest += 1.5;
        } else if direction.length() > 0.1 {
            rest += 0.4;
        }
        self.spread = (self.spread - SPREAD_RECOVERY * dt).max(rest);
        self.kick = (self.kick - KICK_RECOVERY * dt).max(0.0);

        if self.settings.pressed(ctx, Action::Flashlight) {
            self.flashlight_on = !self.flashlight_on;
            self.sound(ctx, "click", 0.4);
        }
    }

    /// Puts the camera, the gun in hand, the muzzle flash and the flashlight where they go.
    /// Behind a menu with no game running, the camera pans across the docking ring instead.
    fn place_view(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let handles = &self.handles;
        if !self.running {
            let pan = (self.clock * 0.12).sin() * 0.7;
            ctx.transform_mut().rotation = Quat::from_rotation_y(pan);
            ctx.set_local_transform_of(handles.camera, &flat(0.0, EYE_HEIGHT, 0.0));
            for gun in handles.guns {
                ctx.set_local_transform_of(gun, &flat(0.0, -100.0, 0.0));
            }
            ctx.set_local_transform_of(handles.flashlight, &flat(-0.22, -0.05, -0.3));
            ctx.set_local_transform_of(handles.muzzle, &flat(0.0, -100.0, 0.0));
            return;
        }
        let view = Transform {
            rotation: Quat::from_rotation_x(self.pitch + self.kick.to_radians()),
            ..flat(0.0, EYE_HEIGHT, 0.0)
        };
        ctx.set_local_transform_of(handles.camera, &view);

        self.flash_timer = (self.flash_timer - dt).max(0.0);
        // The gun drops out of view to switch and reload, sways with a sprint, jumps with a shot.
        let lowered = if self.switch_timer > 0.0 || self.reload_timer > 0.0 {
            0.22
        } else {
            0.0
        };
        let sway = if self.sprinting {
            (self.clock * 11.0).sin() * 0.012
        } else {
            0.0
        };
        for (index, gun) in handles.guns.iter().enumerate() {
            let held = if index == self.weapon {
                Transform {
                    rotation: Quat::from_rotation_x(self.kick.to_radians() * 0.6 - lowered * 1.6),
                    ..flat(
                        0.2 + sway,
                        -0.19 - lowered + sway.abs(),
                        -0.62 + self.kick * 0.012,
                    )
                }
            } else {
                flat(0.0, -100.0, 0.0)
            };
            ctx.set_local_transform_of(*gun, &held);
        }
        let flash_y = if self.flash_timer > 0.0 {
            -0.12
        } else {
            -100.0
        };
        ctx.set_local_transform_of(handles.muzzle, &flat(0.17, flash_y, -1.0));
        let light_y = if self.flashlight_on { -0.05 } else { -100.0 };
        ctx.set_local_transform_of(handles.flashlight, &flat(-0.22, light_y, -0.3));
    }
}

ackee::module!(
    "breachline_rust",
    [
        Game,
        tests::StartsAtTheMenu,
        tests::ClearsTheRing,
        tests::RebindsOnTheContext
    ]
);
