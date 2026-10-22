//! Phase 21 seasons sample in Rust: a day on an island at sixty times, through five kinds of
//! weather. `samples/seasons_cpp` implements the same five components in C++20, one file each;
//! both run the shared scene in `samples/seasons_assets` and behave identically.
//!
//! What each component is for:
//!
//! * [`DayCycle`] reads the clock and the weather and publishes what everything else shows, and
//!   it owns the three ambience beds — it starts them with `play_loop` and drives their volumes
//!   from the wind and from whatever is falling. The engine has an ambience controller of its own
//!   (`ackee_engine::audio::Ambience`), but nothing sets its paths — there is no scene field for
//!   them yet — so a scene that wants beds starts them itself, which is also the only way the
//!   loop half of ABI 1.15 gets exercised by a sample.
//! * [`Forecast`] is the script: clear, rain, storm, clearing, snow, each a preset applied at a
//!   named second over a named transition.
//! * [`Walker`] takes Isla round a fixed loop and gives each footstep the voice of whatever she
//!   is standing on, played at her feet, so the hut's walls muffle the steps she takes behind
//!   it.
//! * [`Lightning`] watches the bolts and makes her flinch at the near ones.
//! * [`SeasonsHud`] draws the time, the forecast and the rest.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares them),
//! so the code uses sin, cos and atan2 rather than quaternion helpers, keeps every value that
//! carries across a frame in a property, and works in `f32` throughout.

use ackee::prelude::*;

// ----- The island, as the generator laid it out ------------------------------------------------
//
// These repeat `crates/ackee_engine/examples/make_seasons_assets/main.rs` and the level, and
// `--survey` on the generator prints the ground at each of them.

/// The waypoints of the walk, closed back to the first: out of the hut's door, down the beach,
/// onto the pier and out to the end of it, back along the planks, home through the lee behind
/// the hut and round the far side.
const WALK: [[f32; 2]; 7] = [
    [0.5, 161.0],
    [2.8, 167.0],
    [5.2, 167.8],
    [5.2, 182.0],
    [5.2, 166.6],
    [-4.5, 160.0],
    [-4.0, 152.5],
];
/// Where the pier's deck is: its middle along X, how wide half of it is, the Z it starts and
/// ends at, and how high the planks are. `Walker` stands on this rather than on the ground.
const PIER_X: f32 = 5.2;
const PIER_HALF_WIDTH: f32 = 1.2;
const PIER_FROM: f32 = 166.0;
const PIER_TO: f32 = 186.0;
const PIER_DECK: f32 = 6.1;
/// Metres at the landward end over which the walk climbs from the beach onto the deck, so that
/// a foot does not teleport up the step.
const PIER_RAMP: f32 = 1.6;

/// Snow lies deeper than this and every footstep is a footstep in snow, whatever is under it.
///
/// A proxy, and knowingly so. The authoritative snow is the surface grid's, per two-metre cell,
/// and there is no ABI for it yet: ABI 1.15 hands gameplay the weather and not the grid. The
/// weather's `snow_cover` is the number the grid settles towards where the sky is open, so on
/// open ground the two agree and under the hut's roof they do not — a walk through the doorway
/// in a blizzard would still crunch. Nothing in this sample walks indoors, which is why the
/// proxy is good enough here and why it is written down rather than hidden.
const SNOW_UNDERFOOT: f32 = 0.5;

// ----- The forecast ----------------------------------------------------------------------------

/// The script: the second it happens at, the preset, how long the change takes, and the strikes
/// a minute to ask for once that change has arrived (zero leaves the preset's own rate alone).
///
/// The storm's own preset asks for six strikes a minute, which over the five seconds this run
/// spends in it is an expected half a bolt: a sample whose lightning you have to be lucky to see
/// is a sample that does not show lightning. So the storm step raises the rate through
/// `set_weather` once the preset has settled — that is the ABI call for "the weather, but this
/// one field different" and this is what it is for. The world's weather is still the preset's;
/// only the cell overhead is busier than a real one.
const FORECAST: [(f32, &str, f32, f32); 5] = [
    (0.0, "clear", 0.0, 0.0),
    (2.0, "drizzle", 2.0, 0.0),
    (6.0, "storm", 2.5, 120.0),
    (16.0, "overcast", 3.0, 0.0),
    (21.0, "blizzard", 4.0, 0.0),
];

/// What the HUD calls each of them.
const FORECAST_NAMES: [&str; 5] = ["CLEAR", "RAIN", "STORM", "CLEARING", "SNOW"];

/// The clock, the beds and everything the rest of the scene reads out of the weather.
///
/// ABI 1.15: `time_of_day`, `sun_direction`, `weather`, `play_loop`, `set_loop_volume`.
#[derive(Component, Debug)]
pub struct DayCycle {
    /// Metres a second of wind that counts as a full-volume bed.
    #[property]
    full_wind: f32,
    /// How long a bed takes to reach a level it is sent to.
    #[property]
    fade_seconds: f32,
    /// The three loops, as their handles. Zero before they are started.
    #[property]
    wind_loop: u32,
    #[property]
    rain_loop: u32,
    #[property]
    snow_loop: u32,
    /// The volume each was last told to go to, in sixteenths. Quantized on purpose: a loop's
    /// volume change is a line in the game report, and a bed that followed the wind to the last
    /// bit would write one every tick and drown the report it is meant to be visible in.
    #[property]
    wind_step: u32,
    #[property]
    rain_step: u32,
    #[property]
    snow_step: u32,
}

impl Default for DayCycle {
    fn default() -> Self {
        Self {
            full_wind: 18.0,
            fade_seconds: 1.2,
            wind_loop: 0,
            rain_loop: 0,
            snow_loop: 0,
            wind_step: 0,
            rain_step: 0,
            snow_step: 0,
        }
    }
}

impl Behaviour for DayCycle {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if self.wind_loop == 0 {
            // Started silent and faded up by the levels below, so that a run that opens clear
            // opens quiet rather than opening on a gale and correcting.
            // Each bed is a looping sound container on the ambience bus (ABI 1.27), which the
            // thunder ducks; an older engine plays the files as plain loops.
            let bed = |ctx: &mut Context<'_>, name: &str| {
                if ctx.has_heard() {
                    ctx.play_container(&format!("sounds/{name}.sound.ron"), 0.0)
                        .0
                } else {
                    ctx.play_loop(&format!("sounds/{name}.wav"), 0.0).0
                }
            };
            self.wind_loop = bed(ctx, "wind_bed");
            self.rain_loop = bed(ctx, "rain_bed");
            self.snow_loop = bed(ctx, "snow_bed");
        }

        let Some(weather) = ctx.weather() else {
            return;
        };
        // The beds. Wind is the steady speed against `full_wind`; the other two are the
        // intensity of what is falling, one each, so only one of them is ever up. Snow is very
        // nearly silent and its bed is recorded that way — most of a blizzard is the wind, and
        // the hiss under it is what says it is snow and not a gale on a dry night.
        let wind = (weather.wind_speed / self.full_wind.max(0.1)).clamp(0.0, 1.0);
        let falling = weather.precipitation_intensity.clamp(0.0, 1.0);
        let (rain, snow) = match weather.precipitation {
            Precipitation::Rain => (falling, 0.0),
            Precipitation::Snow => (0.0, falling),
        };
        self.wind_step = self.bed(ctx, self.wind_loop, self.wind_step, wind);
        self.rain_step = self.bed(ctx, self.rain_loop, self.rain_step, rain);
        self.snow_step = self.bed(ctx, self.snow_loop, self.snow_step, snow);

        // What the HUD and the tests read.
        ctx.set_global("hour", f64::from(ctx.time_of_day()));
        ctx.set_global("wetness", f64::from(weather.wetness));
        ctx.set_global("snow", f64::from(weather.snow_cover));
        ctx.set_global("wind", f64::from(weather.wind_speed));
        // The sun's height above the horizon, which is how the HUD tells day from night without
        // a second call and how the test knows the day turned over.
        ctx.set_global("sun", f64::from(ctx.sun_direction().y));
    }
}

impl DayCycle {
    /// Sends one bed towards `level`, in sixteenths, and returns the sixteenth it is now at.
    fn bed(&self, ctx: &mut Context<'_>, handle: u32, was: u32, level: f32) -> u32 {
        let step = (level * 16.0).round().clamp(0.0, 16.0) as u32;
        if step != was {
            ctx.set_loop_volume(Sound(handle), step as f32 / 16.0);
        }
        step
    }
}

/// The scripted weather: five presets at five times.
///
/// ABI 1.15: `set_weather_preset`, `weather`, `set_weather`.
#[derive(Component, Debug, Default)]
pub struct Forecast {
    /// Seconds since the scene opened.
    #[property]
    elapsed: f32,
    /// How many of [`FORECAST`]'s steps have been applied.
    #[property]
    step: u32,
    /// Whether a strike rate is waiting for its preset to arrive, and when it is due.
    #[property]
    rate_due: bool,
    #[property]
    rate_at: f32,
    #[property]
    rate: f32,
}

impl Behaviour for Forecast {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        while (self.step as usize) < FORECAST.len()
            && self.elapsed >= FORECAST[self.step as usize].0
        {
            let (_, preset, over, rate) = FORECAST[self.step as usize];
            ctx.set_weather_preset(preset, over);
            if rate > 0.0 {
                self.rate = rate;
                self.rate_at = self.elapsed + over;
                self.rate_due = true;
            }
            ctx.set_global("forecast", f64::from(self.step));
            ctx.set_status(FORECAST_NAMES[self.step as usize]);
            self.step += 1;
        }

        // The storm's raised strike rate, once the preset it belongs to has arrived. Setting the
        // weather sends every field towards what it is handed, so this is done at the end of the
        // transition rather than during it: the fields that are still walking would be snapped
        // to wherever they had got to.
        if self.rate_due && self.elapsed >= self.rate_at {
            self.rate_due = false;
            if let Some(mut weather) = ctx.weather() {
                weather.lightning_rate = self.rate;
                ctx.set_weather(&weather, 0.0);
            }
        }
        self.elapsed += dt;
    }
}

/// How near and how far a footstep is heard: full within twelve metres, gone at eighty. The
/// camera watches from about twenty-five.
const FOOTSTEP_NEAR: f32 = 12.0;
const FOOTSTEP_FAR: f32 = 80.0;

/// Isla, walking the loop, with a footstep in the voice of whatever is underfoot.
///
/// ABI 1.15 and older: `terrain_layer_at`, `animation_event_fired`, `play_sound`, `weather`;
/// ABI 1.22's `sound_play_at` puts the footstep at her feet (Phase 40b's occlusion acts on it).
#[derive(Component, Debug)]
pub struct Walker {
    #[property]
    speed: f32,
    /// Which leg of [`WALK`] she is on, and how far along it she has come.
    #[property]
    leg: u32,
    #[property]
    along: f32,
    /// Footsteps heard since the scene opened.
    #[property]
    steps: u32,
}

impl Default for Walker {
    fn default() -> Self {
        Self {
            speed: 1.9,
            leg: 0,
            along: 0.0,
            steps: 0,
        }
    }
}

impl Behaviour for Walker {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        self.along += self.speed * dt;
        // Round the loop, one leg at a time. A `while` rather than an `if`, so a long frame
        // cannot leave her half a leg behind.
        let mut leg = self.leg as usize;
        let mut length = leg_length(leg);
        while self.along >= length {
            self.along -= length;
            leg = (leg + 1) % WALK.len();
            length = leg_length(leg);
        }
        self.leg = leg as u32;

        let from = WALK[leg];
        let to = WALK[(leg + 1) % WALK.len()];
        let t = self.along / length;
        let x = from[0] + (to[0] - from[0]) * t;
        let z = from[1] + (to[1] - from[1]) * t;

        let mut transform = ctx.transform();
        transform.translation = Vec3::new(x, self.ground(ctx, x, z), z);
        // Facing, out of an arctangent rather than a quaternion turning a vector: the two SDKs
        // do not agree on that arithmetic to the bit, and this goes into the cloth solver.
        let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
        if dx * dx + dz * dz > 1e-6 {
            transform.rotation = Quat::from_rotation_y((-dx).atan2(-dz));
        }
        ctx.set_transform(&transform);

        ctx.set_animation_parameter(me, "speed", self.speed);
        ctx.set_animation_parameter(me, "moving", true);

        // Every notify the graph fired in its last evaluation, offered once.
        if ctx.animation_event_fired(me, "Footstep") {
            self.steps += 1;
            let (sound, index) = self.underfoot(ctx, x, z);
            // At her feet, heard from the camera: behind the hut, its walls muffle the step.
            if ctx.has_spatial_sound() {
                let spatial = Spatial::range(FOOTSTEP_NEAR, FOOTSTEP_FAR);
                ctx.play_sound_at(sound, transform.translation, 0.7, spatial);
            } else {
                ctx.play_sound(sound, 0.7);
            }
            ctx.set_global("surface", f64::from(index));
            ctx.set_global("steps", f64::from(self.steps));
        }
    }
}

impl Walker {
    /// How high she stands at a point: the pier's deck out on the planks, the heightfield
    /// everywhere else, and a short ramp between the two at the landward end so that stepping
    /// onto the pier is a step rather than a jump.
    fn ground(&self, ctx: &Context<'_>, x: f32, z: f32) -> f32 {
        let terrain = ctx.terrain_height_at(x, z).unwrap_or(PIER_DECK);
        if !on_pier(x, z) {
            return terrain;
        }
        let up = ((z - PIER_FROM) / PIER_RAMP).clamp(0.0, 1.0);
        terrain + (PIER_DECK - terrain) * (up * up * (3.0 - 2.0 * up))
    }

    /// What her foot is on, as a sound and as the index the HUD names it by.
    ///
    /// Snow first, because snow lies on top of everything else; then the pier, which is a
    /// surface the terrain knows nothing about; then whatever the splat map says.
    fn underfoot(&self, ctx: &Context<'_>, x: f32, z: f32) -> (&'static str, u32) {
        let snow = ctx.weather().map_or(0.0, |weather| weather.snow_cover);
        if snow > SNOW_UNDERFOOT {
            return ("sounds/step_snow.wav", 3);
        }
        if on_pier(x, z) {
            return ("sounds/step_wood.wav", 2);
        }
        match ctx.terrain_layer_at(x, z) {
            Some(layer) if layer.name == "sand" => ("sounds/step_sand.wav", 0),
            // Grass and rock both brush; there is no rock anywhere on this walk, and a third
            // recording for ground she never crosses would be a third recording nobody hears.
            _ => ("sounds/step_grass.wav", 1),
        }
    }
}

/// The length of one leg of the loop, in metres.
fn leg_length(leg: usize) -> f32 {
    let from = WALK[leg];
    let to = WALK[(leg + 1) % WALK.len()];
    let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
    (dx * dx + dz * dz).sqrt().max(0.001)
}

/// Whether a point is over the pier's deck.
fn on_pier(x: f32, z: f32) -> bool {
    (x - PIER_X).abs() <= PIER_HALF_WIDTH && (PIER_FROM..=PIER_TO).contains(&z)
}

/// What Isla does when a bolt comes down close by: eyes wide and brows up for a moment.
///
/// ABI 1.15: `weather_events`, and `set_morph_weight` from the characters half.
#[derive(Component, Debug)]
pub struct Lightning {
    /// How close a strike has to be to be worth flinching at, in metres.
    #[property]
    near: f32,
    /// Seconds a flinch takes to fade.
    #[property]
    hold: f32,
    /// How much of one is left, 0 to 1.
    #[property]
    flinch: f32,
    /// Near strikes since the scene opened.
    #[property]
    strikes: u32,
}

impl Default for Lightning {
    fn default() -> Self {
        Self {
            near: 300.0,
            hold: 0.9,
            flinch: 0.0,
            strikes: 0,
        }
    }
}

impl Behaviour for Lightning {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let here = ctx.transform().translation;
        // The event's own `distance` is from the camera, which is where the thunder is heard
        // from; what she flinches at is how close it came to her.
        for event in ctx.weather_events() {
            if let WeatherEvent::Lightning { position, .. } = event {
                let (dx, dy, dz) = (
                    position.x - here.x,
                    position.y - here.y,
                    position.z - here.z,
                );
                if (dx * dx + dy * dy + dz * dz).sqrt() <= self.near {
                    self.flinch = 1.0;
                    self.strikes += 1;
                    ctx.set_global("strikes", f64::from(self.strikes));
                }
            }
        }

        if self.flinch > 0.0 {
            self.flinch = (self.flinch - dt / self.hold.max(0.01)).max(0.0);
        }
        // Held on the manual layer over whatever the graph is doing, so the walk goes on under
        // it. Three of the fifty-two ARKit shapes are all she is baked with, and these are them.
        ctx.set_morph_weight(me, "eyeWideLeft", self.flinch);
        ctx.set_morph_weight(me, "eyeWideRight", self.flinch);
        ctx.set_morph_weight(me, "browInnerUp", self.flinch * 0.8);
        ctx.set_global("flinch", f64::from(self.flinch));
    }
}

/// The heads-up display: the clock, the forecast, the ground underfoot and what the day has done
/// so far.
#[derive(Component, Debug, Default)]
pub struct SeasonsHud {
    /// The forecast the status line last said, so it is said once rather than every tick.
    #[property]
    shown: f32,
}

impl Behaviour for SeasonsHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let hour = ctx.global("hour") as f32;
        let forecast = (ctx.global("forecast") as usize).min(FORECAST_NAMES.len() - 1);
        let surface = ["SAND", "GRASS", "PIER", "SNOW"][(ctx.global("surface") as usize).min(3)];
        let steps = ctx.global("steps") as i32;
        let strikes = ctx.global("strikes") as i32;
        let wetness = ctx.global("wetness") as f32;
        let snow = ctx.global("snow") as f32;
        let wind = ctx.global("wind") as f32;
        let night = ctx.global("sun") <= 0.0;

        if forecast as f32 != self.shown {
            self.shown = forecast as f32;
            ctx.set_status(FORECAST_NAMES[forecast]);
        }

        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 470.0, 104.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        let minutes = ((hour - hour.floor()) * 60.0) as i32;
        ctx.ui_text(
            Vec2::new(40.0, 32.0),
            36.0,
            &format!(
                "{:02}:{:02}  {}{}",
                hour as i32,
                minutes,
                FORECAST_NAMES[forecast],
                if night { "  - NIGHT" } else { "" }
            ),
            Color::rgb(1.0, 0.95, 0.82),
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(40.0, 76.0),
            24.0,
            // Every number is turned into an integer before it is formatted. Rust's `{:.0}`
            // rounds half away from zero and C++'s `{:.0f}` rounds half to even, and the parity
            // run compares these two HUDs pixel for pixel.
            &format!(
                "{surface}  {steps} STEPS  {strikes} BOLTS  WIND {} M/S  WET {}%  SNOW {}%",
                wind as i32,
                (wetness * 100.0) as i32,
                (snow * 100.0) as i32
            ),
            Color::rgba(0.92, 0.94, 1.0, 0.85),
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(screen.x - 24.0, screen.y - 44.0),
            22.0,
            "Nothing to press: the day runs itself",
            Color::rgba(1.0, 1.0, 1.0, 0.7),
            Align::Right,
        );
    }
}

// The order here is the order the components update in, and it matches the source list in
// samples/seasons_cpp/CMakeLists.txt so both languages run the frame the same way round. The
// day is read before the forecast changes it, so every component in a tick sees one weather;
// the HUD is last, because it draws what the other four have just written.
ackee::module!(
    "seasons_rust",
    [DayCycle, Forecast, Walker, Lightning, SeasonsHud]
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_is_a_closed_loop_of_the_length_the_run_needs() {
        let total: f32 = (0..WALK.len()).map(leg_length).sum();
        // A lap at the scene's 1.55 m/s takes about forty-five seconds, and the run is thirty:
        // the walk is meant to be under way at the end rather than back where it started, so
        // that the snow at the end falls on somebody who is still walking.
        assert!(
            (60.0..90.0).contains(&total),
            "the loop is {total} m, which is not a lap of this island"
        );
    }

    #[test]
    fn the_walk_crosses_grass_the_beach_and_the_pier() {
        // Waypoints 2 and 3 are the foot and the end of the pier and waypoints 0 and 1 are the
        // grass and the beach; the pier test is what tells them apart, and it has to say so
        // for the right ones.
        assert!(on_pier(WALK[2][0], WALK[2][1]), "the foot of the pier");
        assert!(on_pier(WALK[3][0], WALK[3][1]), "the end of the pier");
        assert!(!on_pier(WALK[0][0], WALK[0][1]), "the far side of the hut");
        assert!(!on_pier(WALK[1][0], WALK[1][1]), "the beach, short of it");
    }

    #[test]
    fn the_forecast_is_in_order_and_ends_in_snow() {
        for pair in FORECAST.windows(2) {
            assert!(pair[0].0 < pair[1].0, "the forecast runs forwards");
        }
        assert_eq!(FORECAST.len(), FORECAST_NAMES.len());
        assert_eq!(FORECAST[FORECAST.len() - 1].1, "blizzard");
        // And the last change has time to arrive inside the thirty seconds the test simulates.
        let (at, _, over, _) = FORECAST[FORECAST.len() - 1];
        assert!(at + over <= 28.0, "the snow settles before the run ends");
    }
}
