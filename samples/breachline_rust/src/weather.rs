//! The sky, on the two missions that have one: the dust storm that follows the relay dishes
//! down on Cinder Plain, the blizzard that closes over Frost Shelf, what a bolt does to
//! whoever is standing under it, and the loop under every mission in the game.
//!
//! ABI 1.15: `weather`, `set_weather`, `set_weather_preset`, `time_of_day`, `weather_events`,
//! `play_loop`, `set_loop_volume`, `stop_loop`.
//!
//! How far along a mission's weather is, is **derived** rather than counted: it is how many of
//! the level's targets are down, or how many of its items have been carried off, and a save
//! holds both. So a game loaded into the middle of the storm works the storm out again and
//! applies it, and nothing is ever applied twice - the step it applied last is the whole of
//! what this remembers.
//!
//! A scene with no `weather` section answers `None` to every reading call, and every mission
//! but the two planets is such a scene. Nothing here fails on one: there are no steps to
//! apply, the wind is zero, and what is left is the bed. The same is true of a scene whose assets
//! have not caught up yet - a preset that will not load is logged and left, and a loop of a
//! file that is not there is a handle nothing ever answers to.

use ackee::prelude::*;

use crate::Game;
use crate::combat::Hit;
use crate::layout::*;
use crate::tuning::*;

impl Game {
    /// The mission's weather, step by step, or nothing on a mission that has none.
    fn steps(&self) -> Option<&'static [WeatherStep]> {
        match self.level {
            CINDER => Some(&CINDER_STEPS),
            FROST => Some(&FROST_STEPS),
            _ => None,
        }
    }

    /// How far along it is: a step for every relay dish that is down, or for every data core
    /// carried off. Read out of what a save holds rather than counted as it happens, so a load
    /// lands on the step the save was at.
    fn stage(&self) -> i32 {
        let done = match self.level {
            CINDER => self
                .target_health
                .iter()
                .filter(|left| **left <= 0.0)
                .count(),
            FROST => self.items_taken.count_ones() as usize,
            _ => 0,
        };
        (done as i32).min(3)
    }

    pub(crate) fn run_weather(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.bolt_flash = (self.bolt_flash - dt / BOLT_FLASH).max(0.0);
        let Some(weather) = ctx.weather() else {
            // No sky here: the mission still has its bed, and it plays at whatever the table
            // says rather than at what a wind that does not exist is doing.
            self.weather_on = false;
            self.run_beds(ctx, None);
            return;
        };
        self.weather_on = true;
        // What the HUD, the wind and the tests read. Taken before the step below asks for
        // anything, because a target set this tick is in force on the next one.
        self.hour = ctx.time_of_day();
        self.wind_speed = weather.wind_speed;
        self.wind_bearing = weather.wind_direction;
        self.run_stage(ctx, dt);
        self.run_strikes(ctx);
        ctx.set_global("hour", f64::from(self.hour));
        ctx.set_global("wind", f64::from(self.wind_speed));
        ctx.set_global("strikes", f64::from(self.strikes));
        let name = if self.level == FROST {
            "blizzard"
        } else {
            "storm"
        };
        ctx.set_global(name, f64::from(self.weather_step.max(0)));
        self.run_beds(ctx, Some(weather));
    }

    // ----- The storm, and the blizzard -------------------------------------------------------

    /// The step the mission is on, applied the moment it changes.
    fn run_stage(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(steps) = self.steps() else {
            return;
        };
        let stage = self.stage();
        if stage != self.weather_step {
            self.weather_step = stage;
            self.apply_step(ctx, &steps[stage.max(0) as usize]);
        }
        if self.pin_due {
            self.pin_left -= dt;
            if self.pin_left <= 0.0 {
                self.pin_due = false;
                self.pin_fields(ctx, PIN_SECONDS);
            }
        }
    }

    fn apply_step(&mut self, ctx: &mut Context<'_>, step: &'static WeatherStep) {
        if !step.toast.is_empty() {
            self.say(step.toast);
        }
        self.pin_wind = step.wind;
        self.pin_fog = step.fog;
        self.pin_rate = step.rate;
        if step.preset.is_empty() {
            // Nothing to wait for: the fields are the step, and they walk over its seconds.
            self.pin_due = false;
            self.pin_fields(ctx, step.seconds);
            return;
        }
        ctx.set_weather_preset(step.preset, step.seconds);
        // A step that re-applies the preset it is already walking towards is the same targets
        // over less time, which is the storm closing the last of the distance rather than
        // starting again.
        self.pin_due = step.wind > 0.0 || step.fog > 0.0 || step.rate >= 0.0;
        self.pin_left = step.seconds;
    }

    /// The fields a step holds the weather to, over `seconds`.
    ///
    /// Setting the weather sends **every** field towards what it is handed, so a step that has
    /// a preset waits for that preset's transition rather than landing in the middle of it:
    /// the fields still walking would be snapped to wherever they had got to, and a storm that
    /// stopped half way is not a storm. This is the seasons sample's trick, and it is here for
    /// the same reason.
    fn pin_fields(&mut self, ctx: &mut Context<'_>, seconds: f32) {
        let Some(mut weather) = ctx.weather() else {
            return;
        };
        if self.pin_wind > 0.0 {
            weather.wind_speed = self.pin_wind;
            // A wind that is getting up gusts harder as well, or the rise is a dial being
            // turned rather than weather.
            weather.wind_gustiness = weather.wind_gustiness.max(0.35);
        }
        weather.fog_density += self.pin_fog;
        if self.pin_rate >= 0.0 {
            weather.lightning_rate = self.pin_rate;
        }
        ctx.set_weather(&weather, seconds);
    }

    // ----- Bolts ------------------------------------------------------------------------------

    /// This step's strikes. A bolt is a tick, a place and a seed, so two runs of a scene get
    /// the same ones; what it does to whoever is standing near it is the game's business.
    fn run_strikes(&mut self, ctx: &mut Context<'_>) {
        let player = ctx.transform().translation;
        for event in ctx.weather_events() {
            let WeatherEvent::Lightning { position, .. } = event else {
                continue;
            };
            // The event's own distance is from the active camera, which here is the player's
            // own head; a machine out on the plain needs the distance from itself.
            let near = position.distance(player);
            if near <= BOLT_NEAR {
                self.strikes += 1;
                self.bolt_flash = 1.0;
                // Through the shield, like anything else that lands on the suit. Dev mode
                // takes no damage - a replay is keys alone and cannot dodge a bolt - but it
                // still gets the white and the kick, which is what the run is there to show.
                self.hurt_player(ctx, BOLT_DAMAGE, position);
                self.shake = self.shake.max(1.8);
            } else if near <= BOLT_FELT {
                self.shake = self.shake.max(0.5);
            }
            // A machine is a mast standing in the open with a fleet talking through it.
            for index in 0..self.machines.len() {
                if !self.machines[index].alive {
                    continue;
                }
                let Some(at) = ctx.transform_of(self.machines[index].root) else {
                    continue;
                };
                if at.translation.distance(position) <= BOLT_KILL {
                    // The kill path everything else uses, so it scores and leaves what it
                    // would have left for a shot.
                    self.damage_machine(ctx, index, 10_000.0, at.translation, Hit::Blast);
                }
            }
        }
    }

    // ----- The wind, under foot ---------------------------------------------------------------

    /// What the wind carries a body at along the ground, in metres a second: the drift a
    /// player standing out in it settles at, and what walking into it costs.
    ///
    /// Drag goes with the square of the speed, so this is `WIND_CARRY` times the square of it,
    /// and a boot on rock keeps a quarter of what a boot on ice keeps. It is a speed rather
    /// than a force because the walk has nowhere to keep a force: on ice it is what the slide
    /// is asked to reach, so the gale arrives as the acceleration `ICE_SLIDE` allows, and on a
    /// deck the walk is built fresh every tick and this is added to it.
    ///
    /// Zero indoors, zero in the vacuum and zero in a scene with no sky. A wind that pushed a
    /// player through a bunker wall would be a bug with a forecast.
    pub(crate) fn wind_carry(&self) -> Vec3 {
        let level = self.level();
        if !self.weather_on
            || level.movement == Movement::ZeroG
            || !level.sectors[self.sector].outdoor
        {
            return Vec3::ZERO;
        }
        let grip = if level.movement == Movement::Ice {
            1.0
        } else {
            WIND_GRIP
        };
        let speed = WIND_CARRY * self.wind_speed * self.wind_speed * grip;
        // A bearing clockwise from north of where it blows towards, and north is -Z.
        let towards = self.wind_bearing.to_radians();
        Vec3::new(towards.sin(), 0.0, -towards.cos()) * speed
    }

    // ----- The bed ----------------------------------------------------------------------------

    /// The loops under the mission, started silent and brought up by the levels below - so a
    /// mission that opens in still air opens quiet rather than opening on a gale and
    /// correcting.
    ///
    /// The handles live in the game and never in a save: a loop belongs to the mixer rather
    /// than to the scene, so a handle written into a save would come back naming nothing.
    pub(crate) fn start_beds(&mut self, ctx: &mut Context<'_>) {
        if self.beds_started {
            return;
        }
        self.beds_started = true;
        for (index, bed) in BEDS[self.level].iter().take(BEDS_MAX).enumerate() {
            self.beds[index] = ctx.play_loop(&format!("sounds/{}.wav", bed.file), 0.0);
        }
    }

    /// The beds' volumes, in sixteenths of full.
    ///
    /// Quantized on purpose: every volume change is a line in the game report, and a bed that
    /// followed the wind to the last bit would write one every tick and drown the report it is
    /// meant to be visible in.
    fn run_beds(&mut self, ctx: &mut Context<'_>, weather: Option<Weather>) {
        for (index, bed) in BEDS[self.level].iter().take(BEDS_MAX).enumerate() {
            let level = match bed.follows {
                Follows::Steady => 1.0,
                Follows::Wind => weather.map_or(0.0, |w| w.wind_speed / BED_FULL_WIND),
                Follows::Snow => weather.map_or(0.0, |w| match w.precipitation {
                    Precipitation::Snow => w.precipitation_intensity,
                    Precipitation::Rain => 0.0,
                }),
            };
            let step = (level.clamp(0.0, 1.0) * 16.0).round() as i32;
            // A handle nothing answers to takes its volume all the same, and writes a line in
            // the report about a loop that was never started.
            if step != self.bed_steps[index] && self.beds[index].is_valid() {
                self.bed_steps[index] = step;
                let volume = bed.volume * self.settings.volume * step as f32 / 16.0;
                ctx.set_loop_volume(self.beds[index], volume);
            }
        }
    }

    /// The beds taken down behind a menu: the briefing before a mission is quiet, and so are
    /// the pause screen and the card at the end.
    pub(crate) fn duck_beds(&mut self, ctx: &mut Context<'_>) {
        for index in 0..BEDS_MAX {
            if self.bed_steps[index] > 0 && self.beds[index].is_valid() {
                ctx.set_loop_volume(self.beds[index], 0.0);
            }
            // Forgotten rather than remembered as zero, so that the first tick back in the
            // mission sets whatever the weather is asking for by then.
            self.bed_steps[index] = -1;
        }
    }

    /// The beds stopped before the game lets go of the scene they belong to.
    ///
    /// Nothing in the engine does this for us, and it is worth knowing why: a loop is a piece
    /// of state that outlives the frame that started it, and it lives in the mixer rather than
    /// in the world. `load_scene`, `reload_scene` and loading a save all clear the scene's
    /// entities and leave the mixer alone - so the freighter's hum would go on playing under
    /// the ice shelf, and a run that went back to the menu and out again would stack a second
    /// copy of the same bed on the first.
    pub(crate) fn stop_beds(&mut self, ctx: &mut Context<'_>) {
        for index in 0..BEDS_MAX {
            // Only what is playing: stopping a handle nothing answers to is harmless, but it
            // is a line in the report, and a report with a stop in it for a loop that was
            // never started is a report that has to be explained.
            if self.beds[index].is_valid() {
                ctx.stop_loop(self.beds[index], BED_FADE);
            }
            self.beds[index] = Sound::default();
            self.bed_steps[index] = -1;
        }
        self.beds_started = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mission_has_a_bed_and_no_mission_has_more_than_the_game_holds() {
        assert_eq!(BEDS.len(), LEVELS.len());
        for beds in BEDS {
            assert!(!beds.is_empty(), "a mission with nothing under it");
            assert!(beds.len() <= BEDS_MAX, "more beds than the game holds");
        }
    }

    #[test]
    fn only_the_two_planets_follow_the_weather() {
        for (level, beds) in BEDS.iter().enumerate() {
            let follows = beds.iter().any(|bed| bed.follows != Follows::Steady);
            assert_eq!(
                follows,
                level == CINDER || level == FROST,
                "{} follows the weather it has not got",
                LEVELS[level].name
            );
        }
    }

    #[test]
    fn the_stages_are_a_step_for_each_thing_the_mission_asks_for() {
        // Three relay dishes and three data cores, and a step for each of them and for none of
        // them: the table and the objective cannot drift apart without this saying so.
        assert_eq!(
            LEVELS[CINDER].sectors[0].objective,
            Objective::Destroy(CINDER_STEPS.len() as u32 - 1)
        );
        assert_eq!(
            LEVELS[FROST].sectors[0].objective,
            Objective::Collect(FROST_STEPS.len() as u32 - 1)
        );
        // And the worst of each is out of doors, which is where the wind is allowed to push.
        assert!(LEVELS[CINDER].sectors[0].outdoor);
        assert!(LEVELS[FROST].sectors[0].outdoor);
    }

    #[test]
    fn the_wind_blows_the_way_a_bearing_says_it_does() {
        // North is -Z and east is +X, and a bearing is where it blows towards.
        let blow = |degrees: f32| {
            let towards = degrees.to_radians();
            Vec3::new(towards.sin(), 0.0, -towards.cos())
        };
        assert!(blow(0.0).abs_diff_eq(Vec3::NEG_Z, 1e-5), "north");
        assert!(blow(90.0).abs_diff_eq(Vec3::X, 1e-5), "east");
        assert!(blow(180.0).abs_diff_eq(Vec3::Z, 1e-5), "south");
        assert!(blow(270.0).abs_diff_eq(Vec3::NEG_X, 1e-5), "west");
    }

    #[test]
    fn the_blizzard_moves_a_standing_player_and_the_plain_barely_does() {
        // The two numbers the tuning is for: a couple of metres a second on the ice under the
        // worst of Frost Shelf, and a nuisance on foot in the worst of Cinder Plain.
        let carry = |speed: f32, grip: f32| WIND_CARRY * speed * speed * grip;
        let blizzard = carry(28.0, 1.0);
        assert!(
            (1.8..2.6).contains(&blizzard),
            "the blizzard drifts a standing player at {blizzard} m/s"
        );
        let storm = carry(22.0, WIND_GRIP);
        assert!(
            (0.2..0.6).contains(&storm),
            "the dust storm leans on a walk at {storm} m/s"
        );
        // And the shelf's opening wind is felt without being fought.
        let opening = carry(12.0, 1.0);
        assert!((0.2..0.7).contains(&opening), "the shelf at {opening} m/s");
    }
}
