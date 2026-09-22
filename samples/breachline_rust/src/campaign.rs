//! The campaign: starting a mission, what the player carries into the next one, and the
//! records each one keeps.
//!
//! A mission is a scene file. Starting one is `ctx.load_scene`, with `boot` set to say that
//! the fresh scene is to be played rather than shown behind the menu; the component that wakes
//! up in it reads `boot` in `on_begin_play` and begins the run. The `carry_*` globals go the
//! same way: no scene file names them, so they survive the swap, which is how the mission that
//! is leaving hands the next one what is left of the player.

use ackee::prelude::*;

use crate::layout::*;
use crate::tuning::*;
use crate::{BOOT_NEW_GAME, Game, Records, Screen, Tally};

/// How a mission is named in a line of text: `M03`.
pub(crate) fn mission_label(level: usize) -> String {
    format!("M{:02}", level + 1)
}

impl Game {
    /// The scene file to load for a mission: the dev one while dev mode is on, so that a
    /// replay - keys alone, which cannot aim - can play any mission and not only the first.
    pub(crate) fn scene_file(&self, level: usize) -> String {
        let scene = LEVELS[level].scene;
        if self.dev {
            scene.replace(".ron", "_dev.ron")
        } else {
            scene.to_owned()
        }
    }

    /// Swaps the scene for a mission's and says it is to be played. The mission already loaded
    /// is simply put back, which is also the way out if the host is older than ABI 1.15 and
    /// has no `load_scene`: the first mission is always the startup scene.
    fn load_level(&mut self, ctx: &mut Context<'_>, level: usize) {
        // The bed belongs to the mission that is leaving, and a loop outlives the scene that
        // started it: the freighter's hum would go on playing over the ice.
        self.stop_beds(ctx);
        ctx.set_global("boot", BOOT_NEW_GAME);
        let file = self.scene_file(level);
        if level == self.level || !ctx.load_scene(&file) {
            ctx.reload_scene();
        }
    }

    /// A mission started from scratch: nothing carried, and the loadout its number gives.
    pub(crate) fn start_mission(&mut self, ctx: &mut Context<'_>, level: usize) {
        ctx.set_global("carry", 0.0);
        self.load_level(ctx, level);
    }

    /// New Game. Dev mode has no campaign to start: it restarts whatever scene was loaded, so
    /// that a replay can be pointed at any mission and still begin it by pressing New Game.
    pub(crate) fn new_game(&mut self, ctx: &mut Context<'_>) {
        let level = if self.dev { self.level } else { 0 };
        self.start_mission(ctx, level);
    }

    pub(crate) fn restart_mission(&mut self, ctx: &mut Context<'_>) {
        let level = self.level;
        self.start_mission(ctx, level);
    }

    /// On to the next mission, with what is left of the player.
    pub(crate) fn next_mission(&mut self, ctx: &mut Context<'_>) {
        let next = self.level + 1;
        if next >= LEVELS.len() {
            return;
        }
        let bits = self
            .owned
            .iter()
            .enumerate()
            .fold(0u32, |all, (i, on)| all | (u32::from(*on) << i));
        ctx.set_global("carry", 1.0);
        ctx.set_global("carry_health", f64::from(self.health));
        ctx.set_global("carry_owned", f64::from(bits));
        ctx.set_global("carry_weapon", self.weapon as f64);
        for slot in 0..3 {
            ctx.set_global(&format!("carry_mag{slot}"), f64::from(self.mag[slot]));
            ctx.set_global(
                &format!("carry_reserve{slot}"),
                f64::from(self.reserve[slot]),
            );
        }
        self.load_level(ctx, next);
    }

    /// The guns a mission started from cold hands the player: the carbine always, and the
    /// others once the campaign has reached the mission that first gives them out.
    fn fresh_loadout(&mut self) {
        self.owned = [true, self.level >= 1, self.level >= 2];
        for (slot, weapon) in WEAPONS.iter().enumerate() {
            self.mag[slot] = if self.owned[slot] { weapon.magazine } else { 0 };
            self.reserve[slot] = if self.owned[slot] { weapon.reserve } else { 0 };
        }
        self.weapon = 0;
        self.health = MAX_HEALTH;
    }

    /// What the mission before handed over. Health never arrives so low that the next mission
    /// cannot be started, and the shield is always full: it comes back on its own anyway.
    fn take_carry(&mut self, ctx: &Context<'_>) {
        let owned = ctx.global("carry_owned") as u32;
        self.owned = std::array::from_fn(|i| owned & (1 << i) != 0);
        self.owned[0] = true;
        for (slot, weapon) in WEAPONS.iter().enumerate() {
            let mag = ctx.global(&format!("carry_mag{slot}")) as i32;
            let reserve = ctx.global(&format!("carry_reserve{slot}")) as i32;
            self.mag[slot] = mag.clamp(0, weapon.magazine);
            self.reserve[slot] = reserve.clamp(0, weapon.reserve_max);
        }
        self.weapon = (ctx.global("carry_weapon") as usize).min(2);
        if !self.owned[self.weapon] {
            self.weapon = 0;
        }
        self.health = (ctx.global("carry_health") as f32).clamp(60.0, MAX_HEALTH);
    }

    /// A mission begins. The briefing comes first, with the game paused behind it: what the
    /// player is walking into is worth reading before the mouse is taken away.
    pub(crate) fn begin_run(&mut self, ctx: &mut Context<'_>) {
        self.running = true;
        self.shield = MAX_SHIELD;
        self.score = 0;
        self.kills = 0;
        self.shots = 0;
        self.hits = 0;
        self.crits = 0;
        self.best_chain = 0;
        self.time = 0.0;
        self.tally = Tally::default();
        if ctx.global("carry") > 0.5 {
            self.take_carry(ctx);
        } else {
            self.fresh_loadout();
        }
        ctx.set_global("carry", 0.0);
        self.flashlight_on = true;
        self.since_hit = SHIELD_DELAY;
        self.enter_sector(ctx, 0);
        self.start_beds(ctx);
        self.open_menu(ctx, Screen::Briefing);
    }

    /// The highest mission the player has unlocked: the campaign is played in order, and a
    /// mission is unlocked by finishing the one before it. Dev mode has the lot.
    pub(crate) fn unlocked(&self, ctx: &Context<'_>) -> usize {
        if self.dev {
            return LEVELS.len() - 1;
        }
        (ctx.setting("campaign_unlocked").unwrap_or(0.0).max(0.0) as usize).min(LEVELS.len() - 1)
    }

    /// The best score and the best time on one mission at one difficulty. They are player
    /// settings, like the options: they outlive any one save. The first mission falls back to
    /// the keys the game used when it was the only one there was.
    pub(crate) fn read_records(ctx: &Context<'_>, level: usize, difficulty: usize) -> Records {
        let number = |base: &str| {
            ctx.setting(&format!("{base}_L{level}_{difficulty}"))
                .or_else(|| {
                    (level == 0)
                        .then(|| ctx.setting(&format!("{base}_{difficulty}")))
                        .flatten()
                })
                .unwrap_or(0.0)
        };
        Records {
            score: number("best_score") as u32,
            time: number("best_time") as f32,
        }
    }

    /// A mission has been finished: adds what finishing is worth, keeps whatever it beat, and
    /// unlocks the one after it.
    pub(crate) fn finish_run(&mut self, ctx: &mut Context<'_>) {
        let par = self.level().par_seconds;
        let difficulty = self.settings.difficulty;
        let before = Self::read_records(ctx, self.level, difficulty);
        let health_bonus = (self.health.max(0.0) as u32) * 10;
        let time_bonus = ((par - self.time).max(0.0) * TIME_BONUS) as u32;
        self.score += health_bonus + time_bonus;
        // Dev mode aims for the player: what it scores is not a record, and what it reaches is
        // not progress through the campaign.
        let counts = !self.dev;
        self.tally = Tally {
            health_bonus,
            time_bonus,
            best_score: counts && self.score > before.score,
            best_time: counts && (before.time <= 0.0 || self.time < before.time),
        };
        let key = |base: &str| format!("{base}_L{}_{difficulty}", self.level);
        if self.tally.best_score {
            ctx.set_setting(&key("best_score"), f64::from(self.score));
        }
        if self.tally.best_time {
            ctx.set_setting(&key("best_time"), f64::from(self.time));
        }
        // Also left in globals, where a headless run can see it: a scripted replay has no
        // screen to read the end card off, and finishing is the thing worth proving.
        ctx.set_global("finished", (self.level + 1) as f64);
        ctx.set_global("finished_score", f64::from(self.score));
        ctx.set_global("finished_time", f64::from(self.time));
        if counts {
            let unlocked = ctx.setting("campaign_unlocked").unwrap_or(0.0).max(0.0);
            let reached = (self.level + 1).min(LEVELS.len() - 1) as f64;
            if reached > unlocked {
                ctx.set_setting("campaign_unlocked", reached);
            }
        }
    }
}
