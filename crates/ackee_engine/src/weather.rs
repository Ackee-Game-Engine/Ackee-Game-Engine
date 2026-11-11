//! The weather and the time of day: one state, advanced on the fixed step, that everything
//! else in the frame reads.
//!
//! Before this there was a sky image, a hard-coded foliage direction and a `Wind` resource
//! nobody moved. The problem with that is not that it looks static -- it is that there was
//! nowhere for "it is raining harder now" to live. Cloud cover belongs to the sky, the clouds,
//! the shadows and the exposure; wetness belongs to the materials, the terrain and the
//! friction; the wind belongs to the hair, the cape, the grass and the smoke. A number each of
//! those owned privately would be five numbers to keep in step. So there is one [`Weather`]
//! resource, it is the only thing that changes, and the rest of the engine reads it.
//!
//! **Everything moves, nothing jumps.** Every continuous field is a [`Transition`]: a current
//! value, a target and how long the walk between them takes. [`Weather::set_target`] is how
//! gameplay asks for weather, and asking for a storm over two minutes is one call rather than
//! a coroutine that nudges ten numbers a frame. The curve is a smoothstep rather than a
//! straight line, because a linear ramp is a jump at both ends: the moment the wind starts
//! rising and the moment it stops are both visible, and easing hides them for the cost of one
//! multiply. [`Weather::snap`] is the way to say "now", which a scene load and a network
//! correction both need.
//!
//! **It repeats.** Gusts and lightning are random, and random in a fixed step means seeded:
//! every draw comes from a SplitMix64 stream keyed by the scene's seed, a domain constant and
//! the tick, so nothing depends on the order the systems ran in, on how many threads ran them,
//! or on how many draws a previous tick happened to take. Two runs of the same scene strike
//! the same lightning at the same ticks in the same places, which is what the report's weather
//! hash is able to promise.
//!
//! **The sun is arithmetic, not an asset.** [`sun_direction`] puts the sun where the time of
//! day, the latitude and the date put it, and the lights flagged `sun` and `moon` are turned
//! to match every frame. The model is the textbook declination-and-hour-angle pair, with the
//! simplifications written down at [`solar_declination`]: it is a sky, not an almanac.

use std::path::Path;

use ackee_core::FixedTime;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{SystemAccess, World, WorldView};
use ackee_reflect::PropertyValue;
use ackee_render::{Camera, DirectionalLight};
use ackee_scene::format::{PrecipitationDesc, StormDesc, WeatherDesc, WeatherTransitionDesc};
use ackee_scene::volume::{BlendedVolume, RenderProfile};
use ackee_scene::weather::WeatherPreset;
use ackee_scene::{Transform, format::WindDesc};
use ackee_script_host::ScriptHost;

/// Rain or snow.
pub use ackee_scene::format::PrecipitationKindDesc as PrecipitationKind;
/// Which field of the weather a target is being set on.
///
/// The name lives in the scene format because a save has to write it down; this is the same
/// enum under the name the engine's callers use.
pub use ackee_scene::format::WeatherFieldDesc as WeatherField;

/// Every transitioned field, in the order they are stored, hashed and written to a save.
///
/// The order is the hash's order, so it is not free to change: a run recorded before a
/// reshuffle would not compare with one after it.
pub const WEATHER_FIELDS: [WeatherField; 10] = [
    WeatherField::CloudCover,
    WeatherField::PrecipitationIntensity,
    WeatherField::Wetness,
    WeatherField::SnowCover,
    WeatherField::FogDensity,
    WeatherField::WindDirection,
    WeatherField::WindSpeed,
    WeatherField::WindGustiness,
    WeatherField::LightningRate,
    WeatherField::Temperature,
];

/// How far from the camera a bolt can come down, in metres.
pub const STRIKE_RADIUS: f32 = 800.0;

/// Ticks a gust draw lasts before the next one: half a second at the engine's 60 Hz.
///
/// A gust drawn afresh every tick is white noise, which reads as a shiver rather than as
/// weather. Drawing one every half second and easing between the two nearest draws is value
/// noise, which is the cheapest thing that gusts and lulls at a believable rate. It is counted
/// in ticks rather than seconds so that the sequence depends on the tick alone.
const GUST_PERIOD_TICKS: u64 = 30;

/// Domain constants, so that the gust stream and the lightning stream never share a draw even
/// though they share a seed and a tick.
const DOMAIN_GUST: u64 = 0x5755_5354; // "GUST"
const DOMAIN_LIGHTNING: u64 = 0x424f_4c54; // "BOLT"

/// Metres a second a strike adds to the wind, on the tick it comes down.
///
/// A downdraught rather than a gust: the cold air a storm cell drops arrives with the bolt and
/// is gone in a couple of seconds, which is the difference between weather that is windy and
/// weather that is doing something. It is added on top of the gust noise rather than folded
/// into it, so it survives a lull.
pub const STRIKE_GUST: f32 = 6.0;
/// Seconds the strike's gust takes to decay to nothing, linearly.
pub const STRIKE_GUST_SECONDS: f32 = 2.0;
/// How much harder it rains for a moment after a strike, on the 0-to-1 intensity.
pub const STRIKE_RAIN: f32 = 0.2;
/// Seconds the rain pulse takes to decay to nothing, linearly.
pub const STRIKE_RAIN_SECONDS: f32 = 3.0;
/// How much brighter the sky is at the peak of a flash: a multiplier on whatever sky intensity
/// the volumes and the weather preset had already settled on, scaled by the flash's strength.
///
/// A multiplier rather than a value, because a storm preset has already pulled the sky down to
/// a third and a flash has to be brighter than *that* rather than brighter than a clear noon.
pub const FLASH_SKY_GAIN: f32 = 6.0;
/// Kilolux the sun gains at the peak of a flash, over whatever the scene gave it.
///
/// The renderer's light unit is the kilolux and a scene's sun sits near 1.15, so a bolt at full
/// strength is roughly a direct-sunlight sun for two ticks.
pub const FLASH_INTENSITY: f32 = 90.0;
/// The linear RGB the sun's colour is mixed towards at the peak of a flash: a cold blue-white.
pub const FLASH_COLOUR: [f32; 3] = [0.82, 0.88, 1.0];

/// One field walking from where it is to where it was told to go.
///
/// `start` is kept beside `current` because the curve is measured from where the walk began,
/// not from where it has got to: easing from the current value every tick would flatten into
/// an exponential and never arrive.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Transition {
    current: f32,
    start: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
}

impl Transition {
    /// A field sitting still at `value`.
    pub fn settled(value: f32) -> Self {
        Self {
            current: value,
            start: value,
            target: value,
            elapsed: 0.0,
            duration: 0.0,
        }
    }

    /// The value in force this tick.
    pub fn current(&self) -> f32 {
        self.current
    }

    /// Where it is going, which is where it is when nothing is in flight.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Seconds left of the walk; zero when it has arrived.
    pub fn remaining(&self) -> f32 {
        (self.duration - self.elapsed).max(0.0)
    }

    /// Seconds the whole walk was given.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Where the walk began, which is what the eased curve is measured from.
    ///
    /// Public because the network sends it: a correction that carried only the current value
    /// and the target would have to solve the smoothstep backwards for the start, which is
    /// ill-conditioned at both ends of the curve and would make two machines disagree about a
    /// transition they were told the same thing about.
    pub fn start(&self) -> f32 {
        self.start
    }

    /// Seconds of the walk already taken.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    /// A transition rebuilt from the five numbers that define it, as the network sends them.
    ///
    /// Anything that is not a finite, in-flight walk settles at `current`, which is how a
    /// message from a peer running a different build, or one whose floats were mangled on the
    /// wire, still leaves a usable state behind.
    pub fn restore(current: f32, start: f32, target: f32, elapsed: f32, duration: f32) -> Self {
        let mut transition = Self {
            current,
            start,
            target,
            elapsed,
            duration,
        };
        let in_flight = [current, start, target, elapsed, duration]
            .iter()
            .all(|value| value.is_finite())
            && duration > 0.0
            && elapsed < duration;
        if !in_flight {
            transition.snap(if current.is_finite() { current } else { 0.0 });
        }
        transition
    }

    /// How far along the eased curve the walk is, 0 to 1. A settled field is 1: it has
    /// arrived, whatever it arrived at.
    pub fn progress(&self) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        smoothstep((self.elapsed / self.duration).clamp(0.0, 1.0))
    }

    /// Whether a walk is in flight.
    pub fn moving(&self) -> bool {
        self.duration > 0.0
    }

    fn set_target(&mut self, target: f32, seconds: f32) {
        if !target.is_finite() || !seconds.is_finite() || seconds <= 0.0 {
            self.snap(target);
            return;
        }
        self.start = self.current;
        self.target = target;
        self.elapsed = 0.0;
        self.duration = seconds;
    }

    fn snap(&mut self, value: f32) {
        let value = if value.is_finite() { value } else { 0.0 };
        self.current = value;
        self.start = value;
        self.target = value;
        self.elapsed = 0.0;
        self.duration = 0.0;
    }

    fn advance(&mut self, step: f32) {
        if self.duration <= 0.0 {
            return;
        }
        self.elapsed += step;
        if self.elapsed >= self.duration {
            self.snap(self.target);
            return;
        }
        self.current =
            self.start + (self.target - self.start) * smoothstep(self.elapsed / self.duration);
    }

    fn to_desc(self, field: WeatherField) -> Option<WeatherTransitionDesc> {
        self.moving().then_some(WeatherTransitionDesc {
            field,
            start: self.start,
            target: self.target,
            elapsed: self.elapsed,
            duration: self.duration,
        })
    }

    fn from_desc(desc: &WeatherTransitionDesc, current: f32) -> Self {
        let mut transition = Self {
            current,
            start: desc.start,
            target: desc.target,
            elapsed: desc.elapsed,
            duration: desc.duration,
        };
        let in_flight = desc.duration.is_finite()
            && desc.duration > 0.0
            && desc.elapsed.is_finite()
            && desc.elapsed < desc.duration;
        if !in_flight {
            transition.snap(current);
        }
        transition
    }
}

/// The classic 3t^2 - 2t^3, which is zero-slope at both ends.
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A bolt the weather scheduled this tick.
///
/// The seed rather than a mesh: the bolt is a seeded random walk that the renderer draws and
/// the network replicates in later milestones, and every machine that has the seed draws the
/// same one without anyone sending geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightningStrike {
    /// The fixed tick it was scheduled on.
    pub tick: u64,
    /// Where it comes down, in world space: around the camera within [`STRIKE_RADIUS`].
    pub position: Vec3,
    /// The seed the bolt's shape, its branches and its flash are drawn from.
    pub seed: u64,
}

/// The light a bolt throws while it is on screen.
///
/// It is a *value the weather publishes* rather than something the weather writes into the
/// lights, and that is the whole design of it: [`update_sun_and_moon`] rewrites the sun's
/// rotation every frame in `PostUpdate`, so a flash that set the rotation itself would be
/// overwritten on the very next frame by a system that had never heard of it. Instead the sun
/// system asks [`Weather::flash`] what is going on and blends the flash in itself, and the
/// renderer's feed reads the same value for the sky and — later — for lighting the clouds from
/// inside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flash {
    /// 1 on the tick the bolt came down, falling to 0 as the frames run out.
    pub strength: f32,
    /// A unit vector towards the top of the bolt from where the camera stood when it struck,
    /// which is the direction a directional light standing in for it shines *from*.
    pub direction: Vec3,
    /// Fixed ticks left, counting this one. Never zero: a spent flash is `None`.
    pub frames_left: u32,
}

/// The whole of the weather as one value: what a server sends and what a client applies.
///
/// Every continuous field travels as its whole [`Transition`] rather than as the value in
/// force, because a client goes on simulating between messages: told only "the wind is at 4
/// m/s" it would hold there until the next message and then jump, and told "it is at 4 and
/// walking to 12, 30 seconds in of 90" it walks the rest of the way by itself and the next
/// message finds it already close. That is what makes a message a second apart enough.
///
/// The clock and the place (the time of day, the latitude and the date) snap: they are read
/// from the same arithmetic on both machines, so they agree to a tick without help and a
/// transition on them would be a transition on nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherState {
    /// The fixed tick the sender had advanced to.
    pub tick: u64,
    pub time_of_day: f32,
    pub day_length: f32,
    pub advance_time: bool,
    pub latitude: f32,
    pub date: u32,
    pub precipitation_kind: PrecipitationKind,
    /// The sender's [`Weather::changes`], so a receiver raises `WeatherChanged` on the same
    /// edges the sender did.
    pub changes: u64,
    /// Every field's transition, in [`WEATHER_FIELDS`] order.
    pub fields: [Transition; WEATHER_FIELDS.len()],
    /// The preset in force by name, for the look and for the receiver's own save.
    pub preset: Option<String>,
    /// The bolts the sender scheduled since it last sent.
    pub strikes: Vec<LightningStrike>,
    /// The storm cells over the world and the air's humidity, from the sender's
    /// [`crate::weather_map::WeatherMap`] (Phase 53): the movers, never a grid.
    pub storms: Vec<crate::weather_map::StormCell>,
    pub humidity: f32,
    /// How far the sender's forecast has got, if it is playing one (Phase 53b).
    pub forecast: Option<crate::weather_map::ForecastProgress>,
}

/// A preset in force, and how far into taking effect it is.
#[derive(Debug, Clone, PartialEq)]
struct ActivePreset {
    profile: RenderProfile,
    elapsed: f32,
    duration: f32,
}

impl ActivePreset {
    fn progress(&self) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        smoothstep((self.elapsed / self.duration).clamp(0.0, 1.0))
    }
}

/// The weather and the clock: the whole of what Phase 21 simulates.
///
/// A world has one of these only where the scene asked for weather. Its absence is meaningful
/// and is checked for everywhere: a scene without it runs, renders and reports exactly as it
/// did before there was any of this.
#[derive(Debug, Clone, PartialEq)]
pub struct Weather {
    /// Local solar time in hours, 0 to 24. There are no time zones: noon is when the sun is
    /// highest, wherever the latitude puts that.
    pub time_of_day: f32,
    /// Real seconds one game day takes. Zero freezes the clock.
    pub day_length: f32,
    /// Whether the clock runs.
    pub advance_time: bool,
    /// Degrees north of the equator; negative is south.
    pub latitude: f32,
    /// Day of the year, 1 to 366.
    pub date: u32,
    /// Rain or snow. A switch, not a dial: see [`ackee_scene::format::PrecipitationDesc`].
    pub precipitation_kind: PrecipitationKind,
    /// Bolts scheduled this tick, cleared at the start of the next one. The renderer draws
    /// them, the audio sounds them and [`crate::netplay`] sends them to the clients.
    pub strikes: Vec<LightningStrike>,
    /// How far above the ground a bolt starts, in metres. See
    /// [`ackee_scene::format::WeatherDesc::cloud_base`].
    pub cloud_base: f32,
    /// Fixed ticks a bolt's mesh is drawn for.
    pub bolt_frames: u32,
    /// Fixed ticks a flash lasts.
    pub flash_frames: u32,
    /// The sound a strike plays, relative to the asset directory. `None` is a silent storm.
    pub thunder: Option<String>,
    fields: [Transition; WEATHER_FIELDS.len()],
    gust: f32,
    /// The downdraught the last bolt brought, in metres a second, decaying to nothing.
    gust_spike: f32,
    /// The extra rain the last bolt brought, on the 0-to-1 intensity, decaying to nothing.
    rain_pulse: f32,
    flash: Option<Flash>,
    seed: u64,
    tick: u64,
    preset_name: Option<String>,
    active: Option<ActivePreset>,
    previous: Option<RenderProfile>,
    authority: bool,
    changes: u64,
    pending_strikes: Vec<LightningStrike>,
    /// The weather where the camera is, when the world's weather varies (Phase 53): what the
    /// accessors read. `None` while the map has nothing that varies, so a scene of presets
    /// alone reads and hashes the global fields exactly as before.
    local: Option<crate::weather_map::WeatherSample>,
    /// The scene's climate and forecast, kept for its save (the map does the work).
    climate: Option<ackee_scene::weather_map::ClimateDesc>,
    forecast: Option<String>,
    /// What follows the year (Phase 53e).
    seasons: Option<ackee_scene::weather_map::SeasonsDesc>,
    /// The sky's events and the storm's variety (Phase 53g).
    sky_events: Option<ackee_scene::weather_map::SkyEventsDesc>,
    surfaces: Option<ackee_scene::weather_map::SurfaceFeaturesDesc>,
    /// Who presses tracks into the ground (Phase 54a): see [`Weather::tracks`].
    tracks: ackee_scene::gameplay::rules::tags::TagQuery,
}

impl Default for Weather {
    fn default() -> Self {
        Self::from_desc(&WeatherDesc::default(), 1)
    }
}

impl Weather {
    /// The weather a scene's `environment.weather` describes, with the scene's seed.
    ///
    /// The seed is the scene's rather than one of the weather's own because it is the same
    /// determinism: two runs of a scene draw the same foliage, the same particles and now the
    /// same gusts, and a scene that changed its seed to get different weather should get a
    /// different everything.
    pub fn from_desc(desc: &WeatherDesc, seed: u32) -> Self {
        let mut weather = Self {
            time_of_day: desc.time_of_day.rem_euclid(24.0),
            day_length: desc.day_length.max(0.0),
            advance_time: desc.advance_time,
            latitude: desc.latitude.clamp(-90.0, 90.0),
            date: desc.date.clamp(1, 366),
            precipitation_kind: desc.precipitation.kind,
            strikes: Vec::new(),
            cloud_base: desc.cloud_base.max(1.0),
            bolt_frames: desc.bolt_frames,
            flash_frames: desc.flash_frames,
            thunder: desc.thunder.clone(),
            fields: [
                Transition::settled(desc.cloud_cover),
                Transition::settled(desc.precipitation.intensity),
                Transition::settled(desc.wetness),
                Transition::settled(desc.snow_cover),
                Transition::settled(desc.fog_density),
                Transition::settled(desc.wind.direction),
                Transition::settled(desc.wind.speed),
                Transition::settled(desc.wind.gustiness),
                Transition::settled(desc.storm.lightning_rate),
                Transition::settled(desc.temperature),
            ],
            gust: 0.0,
            gust_spike: 0.0,
            rain_pulse: 0.0,
            flash: None,
            seed: u64::from(seed),
            tick: 0,
            preset_name: desc.preset.clone(),
            active: None,
            previous: None,
            authority: true,
            changes: 0,
            pending_strikes: Vec::new(),
            local: None,
            climate: desc.climate,
            forecast: desc.forecast.clone(),
            seasons: desc.seasons.clone(),
            sky_events: desc.sky_events.clone(),
            surfaces: desc.surfaces,
            tracks: desc.tracks.clone(),
        };
        // A save writes down what it caught in flight, so a storm that was still rolling in
        // goes on rolling in rather than arriving on load.
        for transition in &desc.transitions {
            let slot = &mut weather.fields[index(transition.field)];
            *slot = Transition::from_desc(transition, slot.current);
        }
        weather
    }

    /// The state as a scene file writes it: what a save stores and what a load reads back.
    pub fn to_desc(&self) -> WeatherDesc {
        WeatherDesc {
            time_of_day: self.time_of_day,
            day_length: self.day_length,
            advance_time: self.advance_time,
            latitude: self.latitude,
            date: self.date,
            cloud_cover: self.field(WeatherField::CloudCover),
            precipitation: PrecipitationDesc {
                kind: self.precipitation_kind,
                // The field, not [`Weather::precipitation_intensity`]: a save caught in the
                // three seconds after a bolt would otherwise write the pulse down as the
                // weather, and every load of it would rain a fifth harder than the one before.
                intensity: self.field(WeatherField::PrecipitationIntensity),
            },
            wetness: self.wetness(),
            snow_cover: self.snow_cover(),
            fog_density: self.field(WeatherField::FogDensity),
            wind: WindDesc {
                direction: self.field(WeatherField::WindDirection).rem_euclid(360.0),
                speed: self.field(WeatherField::WindSpeed),
                gustiness: self.wind_gustiness(),
            },
            storm: StormDesc {
                lightning_rate: self.field(WeatherField::LightningRate),
            },
            temperature: self.field(WeatherField::Temperature),
            cloud_base: self.cloud_base,
            bolt_frames: self.bolt_frames,
            flash_frames: self.flash_frames,
            thunder: self.thunder.clone(),
            preset: self.preset_name.clone(),
            preset_applied: self.preset_name.is_some(),
            transitions: WEATHER_FIELDS
                .iter()
                .filter_map(|&field| self.fields[index(field)].to_desc(field))
                .collect(),
            climate: self.climate,
            forecast: self.forecast.clone(),
            seasons: self.seasons.clone(),
            sky_events: self.sky_events.clone(),
            surfaces: self.surfaces,
            // The grid's, which the save writes in beside this (`game::save_scene`).
            deep_snow_save: None,
            tracks: self.tracks.clone(),
        }
    }

    /// Who presses tracks into snow, mud and puddles (Phase 54a): the weather section's
    /// `tracks`, a gameplay tag query an entity's tags must match. Empty, everyone.
    pub fn tracks(&self) -> &ackee_scene::gameplay::rules::tags::TagQuery {
        &self.tracks
    }

    /// The fixed tick the state was last advanced on.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// The seed every draw is keyed by: the scene's.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The preset last applied by name, for a save and for the editor.
    pub fn preset_name(&self) -> Option<&str> {
        self.preset_name.as_deref()
    }

    /// Whether this machine decides what the weather does.
    ///
    /// A standalone game and a server have authority; a client does not. What the flag turns
    /// off on a client is exactly one thing — drawing bolts in [`Weather::advance`] — because
    /// that is the only place the simulation makes a decision rather than carrying one out.
    /// Everything else (the clock, the transitions, the gust) is the same arithmetic on the
    /// same numbers, so a client goes on running it between messages and only the strikes
    /// have to travel.
    pub fn has_authority(&self) -> bool {
        self.authority
    }

    /// Says whether this machine decides. [`crate::netplay::start_server`] and
    /// [`crate::netplay::start_client`] set it at the start of a session and
    /// [`crate::netplay::stop`] gives it back.
    pub fn set_authority(&mut self, authority: bool) {
        self.authority = authority;
    }

    /// How many times gameplay has asked for a change: a target set, a field snapped, a preset
    /// applied, the clock moved.
    ///
    /// The number itself means nothing; what matters is that it differs from the one seen
    /// last. A server sends the whole state whenever it has moved on, and the events system
    /// raises `WeatherChanged` on the same edge, so neither has to diff ten transitions to
    /// notice that gameplay asked for a storm.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Records that something asked for a change.
    fn changed(&mut self) {
        self.changes = self.changes.wrapping_add(1);
    }

    /// One field's transition, whole.
    pub fn transition(&self, field: WeatherField) -> &Transition {
        &self.fields[index(field)]
    }

    /// One field's value this tick.
    pub fn field(&self, field: WeatherField) -> f32 {
        self.fields[index(field)].current
    }

    /// Where a field is heading.
    pub fn target(&self, field: WeatherField) -> f32 {
        self.fields[index(field)].target
    }

    /// Sends a field towards `value` over `seconds`, from wherever it is now.
    ///
    /// Zero (or a value that is not finite) snaps, which is what [`Weather::snap`] says more
    /// plainly. A direction is turned the short way round: asking a northerly to become a
    /// north-westerly turns it 45 degrees, not 315.
    pub fn set_target(&mut self, field: WeatherField, value: f32, seconds: f32) {
        let value = if field == WeatherField::WindDirection {
            let current = self.fields[index(field)].current;
            current + shortest_turn(current, value)
        } else {
            value
        };
        self.fields[index(field)].set_target(value, seconds);
        self.changed();
    }

    /// Puts a field at `value` now, cancelling anything in flight on it.
    pub fn snap(&mut self, field: WeatherField, value: f32) {
        self.fields[index(field)].snap(value);
        self.changed();
    }

    /// Whether the scene has a climate (Phase 53): temperature that follows the clock, the
    /// season and the height, and puddles that fill on their own.
    pub fn has_climate(&self) -> bool {
        self.climate.is_some()
    }

    /// The sky's events, if the scene asks for them (Phase 53g).
    /// What the surfaces do beyond wetting and snowing (Phase 53f), if the scene says.
    pub fn surfaces(&self) -> Option<ackee_scene::weather_map::SurfaceFeaturesDesc> {
        self.surfaces
    }

    pub fn sky_events(&self) -> Option<&ackee_scene::weather_map::SkyEventsDesc> {
        self.sky_events.as_ref()
    }

    /// The thunder a bolt `distance` metres off with `seed` plays: one of the sky events'
    /// lists, chosen by the seed, or the weather's one sound.
    pub fn thunder_for(&self, distance: f32, seed: u64) -> Option<String> {
        self.sky_events
            .as_ref()
            .and_then(|sky| sky.thunder(distance, seed))
            .map(str::to_owned)
            .or_else(|| self.thunder.clone())
    }

    /// What follows the year, if the scene says (Phase 53e).
    pub fn seasons(&self) -> Option<&ackee_scene::weather_map::SeasonsDesc> {
        self.seasons.as_ref()
    }

    /// Where in the year it is, as [`ackee_scene::weather_map::SeasonalTintDesc::at`] takes
    /// it: 0 mid-spring to 3 mid-winter, pinned or from the date and the latitude.
    pub fn season_position(&self) -> f32 {
        if let Some(pinned) = self.seasons.as_ref().and_then(|s| s.pinned) {
            return pinned.rem_euclid(4.0);
        }
        let (index, progress) = crate::weather_map::season(self.date, self.latitude);
        (index as f32 + progress - 0.5).rem_euclid(4.0)
    }

    /// The weather where the camera is, when the world's varies; `None` when it is the same
    /// everywhere.
    pub fn local(&self) -> Option<&crate::weather_map::WeatherSample> {
        self.local.as_ref()
    }

    /// Sets the weather at the camera from the map ([`crate::weather_map`]); `None` puts the
    /// accessors back on the global fields.
    pub fn set_local(&mut self, local: Option<crate::weather_map::WeatherSample>) {
        self.local = local;
    }

    /// The weather everywhere, before volumes, storms and the climate: the global fields.
    pub fn base_sample(&self) -> crate::weather_map::WeatherSample {
        let temperature = self.field(WeatherField::Temperature);
        crate::weather_map::WeatherSample {
            cloud_cover: self.field(WeatherField::CloudCover),
            cloud_type: 1.0,
            precipitation: self.field(WeatherField::PrecipitationIntensity),
            kind: self.precipitation_kind,
            temperature,
            humidity: 0.0,
            wind_direction: self.field(WeatherField::WindDirection).rem_euclid(360.0),
            wind_speed: self.field(WeatherField::WindSpeed),
            fog_density: self.field(WeatherField::FogDensity),
            lightning_rate: self.field(WeatherField::LightningRate),
        }
    }

    /// What is falling where the camera is: the kind, or for `Auto` what the temperature makes
    /// of it (Phase 53c).
    pub fn falling_kind(&self) -> PrecipitationKind {
        match &self.local {
            Some(local) => local.kind.at_temperature(local.temperature),
            None => self.precipitation_kind.at_temperature(self.temperature()),
        }
    }

    /// The air's humidity where the camera is, 0 to 1; 0 without a climate.
    pub fn humidity(&self) -> f32 {
        self.local.as_ref().map_or(0.0, |l| l.humidity)
    }

    /// The kind of cloud overhead: 0 stratus, 1 cumulus, 2 cumulonimbus, blended between.
    pub fn cloud_type(&self) -> f32 {
        self.local.as_ref().map_or(1.0, |l| l.cloud_type)
    }

    pub fn cloud_cover(&self) -> f32 {
        self.local
            .as_ref()
            .map_or_else(|| self.field(WeatherField::CloudCover), |l| l.cloud_cover)
    }

    /// How hard it is coming down this tick, 0 to 1, including the pulse a bolt brings.
    ///
    /// A strike adds [`STRIKE_RAIN`] and it decays to nothing over [`STRIKE_RAIN_SECONDS`].
    /// The pulse is *over* the transition rather than in it, so the storm goes on arriving at
    /// the intensity it was sent to while the squall rides on top and the cap at 1 means a
    /// storm already at full does not get a pulse it has no room for.
    pub fn precipitation_intensity(&self) -> f32 {
        let base = self.local.as_ref().map_or_else(
            || self.field(WeatherField::PrecipitationIntensity),
            |l| l.precipitation,
        );
        (base + self.rain_pulse).clamp(0.0, 1.0)
    }

    /// What the last bolt still adds to the precipitation everywhere, 0 to [`STRIKE_RAIN`]:
    /// the part of [`Weather::precipitation_intensity`] that is not the field's.
    pub fn rain_pulse(&self) -> f32 {
        self.rain_pulse
    }

    pub fn wetness(&self) -> f32 {
        self.field(WeatherField::Wetness)
    }

    pub fn snow_cover(&self) -> f32 {
        self.field(WeatherField::SnowCover)
    }

    pub fn fog_density(&self) -> f32 {
        self.local
            .as_ref()
            .map_or_else(|| self.field(WeatherField::FogDensity), |l| l.fog_density)
    }

    /// Degrees clockwise from north of where the wind blows *towards*, wrapped to 0..360.
    pub fn wind_direction(&self) -> f32 {
        self.local
            .as_ref()
            .map_or_else(
                || self.field(WeatherField::WindDirection),
                |l| l.wind_direction,
            )
            .rem_euclid(360.0)
    }

    /// The steady wind, in metres a second, before the gust.
    pub fn wind_speed(&self) -> f32 {
        self.local
            .as_ref()
            .map_or_else(|| self.field(WeatherField::WindSpeed), |l| l.wind_speed)
    }

    pub fn wind_gustiness(&self) -> f32 {
        self.field(WeatherField::WindGustiness)
    }

    pub fn lightning_rate(&self) -> f32 {
        self.local.as_ref().map_or_else(
            || self.field(WeatherField::LightningRate),
            |l| l.lightning_rate,
        )
    }

    pub fn temperature(&self) -> f32 {
        self.local
            .as_ref()
            .map_or_else(|| self.field(WeatherField::Temperature), |l| l.temperature)
    }

    /// What this tick's gust adds to the speed, in metres a second. Never negative: a gust is
    /// a push above the mean, and a lull is the absence of one.
    ///
    /// The value noise plus whatever is left of the last bolt's downdraught
    /// ([`STRIKE_GUST`], decaying over [`STRIKE_GUST_SECONDS`]).
    pub fn gust(&self) -> f32 {
        self.gust + self.gust_spike
    }

    /// The light a bolt is throwing this tick, or `None` when none is.
    ///
    /// Read by [`update_sun_and_moon`], which blends the sun towards it, and by
    /// [`crate::render_volumes`], which brightens the sky by [`FLASH_SKY_GAIN`] times the
    /// strength. The renderer's cloud pass is meant to read it too, to light the cloud deck
    /// from inside; nothing in the engine stops it.
    pub fn flash(&self) -> Option<Flash> {
        self.flash
    }

    /// The wind every groom, garment, blade of grass and smoke puff feels: the bearing turned
    /// into a vector, at the steady speed plus this tick's gust.
    pub fn wind_vector(&self) -> Vec3 {
        let radians = self.wind_direction().to_radians();
        // North is -Z and east is +X, so a bearing clockwise from north is (sin, -cos).
        Vec3::new(radians.sin(), 0.0, -radians.cos()) * (self.wind_speed() + self.gust())
    }

    /// Sends every field the preset names towards its target over `seconds`, and takes the
    /// preset's render overrides as the look to blend towards over the same time.
    ///
    /// `seconds` rather than the preset's own `transition` so that the caller can say "now" on
    /// a load and "over two minutes" in play with one preset file; pass `preset.transition`
    /// where the file should decide.
    pub fn apply_preset(&mut self, preset: &WeatherPreset, seconds: f32) {
        if let Some(value) = preset.cloud_cover {
            self.set_target(WeatherField::CloudCover, value, seconds);
        }
        if let Some(precipitation) = preset.precipitation {
            // The kind switches at once. There is nothing between rain and snow to walk
            // through, and half of each is neither.
            self.precipitation_kind = precipitation.kind;
            self.set_target(
                WeatherField::PrecipitationIntensity,
                precipitation.intensity,
                seconds,
            );
        }
        if let Some(value) = preset.wetness {
            self.set_target(WeatherField::Wetness, value, seconds);
        }
        if let Some(value) = preset.snow_cover {
            self.set_target(WeatherField::SnowCover, value, seconds);
        }
        if let Some(value) = preset.fog_density {
            self.set_target(WeatherField::FogDensity, value, seconds);
        }
        if let Some(wind) = preset.wind {
            self.set_target(WeatherField::WindDirection, wind.direction, seconds);
            self.set_target(WeatherField::WindSpeed, wind.speed, seconds);
            self.set_target(WeatherField::WindGustiness, wind.gustiness, seconds);
        }
        if let Some(storm) = preset.storm {
            self.set_target(WeatherField::LightningRate, storm.lightning_rate, seconds);
        }
        if let Some(value) = preset.temperature {
            self.set_target(WeatherField::Temperature, value, seconds);
        }
        self.take_look(preset, seconds);
    }

    /// The preset's look, in force at once, without moving a single field.
    ///
    /// What a load does with a save's preset: the state in the save is already where the
    /// preset sent it, some time ago, and setting the targets again would wind the weather
    /// back to the moment it was asked for.
    pub fn apply_preset_look(&mut self, preset: &WeatherPreset) {
        self.take_look(preset, 0.0);
    }

    /// Moves the clock to `hours` (0 to 24), wrapping anything outside the day.
    ///
    /// The clock jumps rather than walks: there is no transition on the time of day, because
    /// "it is now dusk" is a cut, and a scrubber in the editor and a `set_time_of_day` from
    /// gameplay both mean the same thing by it.
    pub fn set_time_of_day(&mut self, hours: f32) {
        let hours = if hours.is_finite() { hours } else { 0.0 };
        self.time_of_day = hours.rem_euclid(24.0);
        self.changed();
    }

    fn take_look(&mut self, preset: &WeatherPreset, seconds: f32) {
        self.changed();
        // The look the weather is leaving is whatever was fully in force, which is the last
        // preset only once its own transition finished; one that was still arriving is dropped
        // rather than kept as a third layer, because a crossfade of three looks is a mud.
        self.previous = self
            .active
            .as_ref()
            .filter(|active| active.progress() >= 1.0)
            .map(|active| active.profile.clone());
        let duration = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        self.active = (!preset.profile.is_empty()).then(|| ActivePreset {
            profile: preset.profile.clone(),
            elapsed: 0.0,
            duration,
        });
        if self.active.is_none() {
            self.previous = None;
        }
    }

    /// Names the preset in force, for the save and the editor. Separate from
    /// [`Weather::apply_preset`] because a preset built in code has no name to write down.
    pub fn set_preset_name(&mut self, name: Option<String>) {
        self.preset_name = name;
    }

    /// The preset's render overrides as [`ackee_scene::volume::blend`] takes them: the look
    /// being left at full weight, then the look being taken at how far the transition has come.
    ///
    /// Applying the old one whole and then lerping to the new one by the progress is a
    /// straight crossfade between the two, and it is the volume blend doing it rather than a
    /// second blend written for weather.
    pub fn profile_volumes(&self) -> Vec<BlendedVolume> {
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut volumes = Vec::with_capacity(2);
        if let Some(previous) = self.previous.as_ref() {
            volumes.push(BlendedVolume {
                profile: previous.clone(),
                weight: 1.0,
                priority: 0,
                source: "Weather (fading)".to_owned(),
            });
        }
        volumes.push(BlendedVolume {
            profile: active.profile.clone(),
            weight: active.progress(),
            priority: 1,
            source: "Weather".to_owned(),
        });
        volumes
    }

    /// One fixed step: the clock, the transitions, the gust, the bolts and the preset's blend.
    ///
    /// `camera` is where the bolts come down around. Taking it as an argument rather than
    /// looking it up keeps the whole tick testable without a world, which is what the
    /// ten-thousand-tick determinism test runs against.
    ///
    /// Without authority ([`Weather::has_authority`]) no bolt is drawn here: a client's bolts
    /// are the server's, handed to it by [`Weather::receive_strike`], and this tick fires
    /// whichever of them have arrived.
    pub fn advance(&mut self, step: f32, tick: u64, camera: Vec3) {
        self.tick = tick;
        self.strikes.clear();
        self.strikes.append(&mut self.pending_strikes);
        if self.advance_time && self.day_length > 0.0 {
            self.time_of_day += 24.0 * step / self.day_length;
            while self.time_of_day >= 24.0 {
                self.time_of_day -= 24.0;
                self.date = self.date % 366 + 1;
            }
        }
        for transition in &mut self.fields {
            transition.advance(step);
        }
        // A bearing that has been turned the short way round a few times drifts out of its
        // range; bringing it back once it has settled keeps the number, and so the hash,
        // bounded. Only once it has settled: doing it mid-walk would teleport it.
        let bearing = &mut self.fields[index(WeatherField::WindDirection)];
        if !bearing.moving() && !(0.0..360.0).contains(&bearing.current) {
            bearing.snap(bearing.current.rem_euclid(360.0));
        }
        if let Some(active) = self.active.as_mut() {
            active.elapsed = (active.elapsed + step).min(active.duration.max(0.0));
            if active.progress() >= 1.0 {
                self.previous = None;
            }
        }
        self.gust = gust_at(self.seed, tick) * self.wind_gustiness() * self.wind_speed();
        if self.authority {
            self.schedule_lightning(step, tick, camera);
        }
        self.advance_storm(step, camera);
    }

    /// What a bolt leaves behind: the flash counting down, and the gust and rain spikes
    /// decaying.
    ///
    /// All three live in the state rather than beside it, so all three are in
    /// [`Weather::hash`] and two runs that struck the same bolts are still bit-identical three
    /// seconds later. A client whose copy of a strike arrived late spikes late — by the trip's
    /// latency, the same amount its bolt is late by — which is the price of firing a late bolt
    /// rather than dropping it ([`Weather::receive_strike`]).
    fn advance_storm(&mut self, step: f32, camera: Vec3) {
        // Decay first, so the tick a bolt comes down is the tick the spike is whole.
        let decay =
            |value: f32, total: f32, seconds: f32| (value - total * step / seconds).max(0.0);
        self.gust_spike = decay(self.gust_spike, STRIKE_GUST, STRIKE_GUST_SECONDS);
        self.rain_pulse = decay(self.rain_pulse, STRIKE_RAIN, STRIKE_RAIN_SECONDS);
        self.flash = self.flash.and_then(|flash| {
            let frames_left = flash.frames_left.saturating_sub(1);
            (frames_left > 0).then(|| Flash {
                strength: frames_left as f32 / self.flash_frames.max(1) as f32,
                frames_left,
                ..flash
            })
        });
        // The last bolt of a tick wins the flash. There is at most one (see
        // [`Weather::schedule_lightning`]) unless a client was handed several at once, and two
        // flashes in one tick are one flash however they are combined.
        let Some(&strike) = self.strikes.last() else {
            return;
        };
        self.gust_spike = STRIKE_GUST;
        self.rain_pulse = STRIKE_RAIN;
        if self.flash_frames > 0 {
            let top = strike.position + Vec3::Y * self.cloud_base;
            // From where the camera stands towards the top of the bolt. A directional light
            // has no position, so "the light comes from over there" is the most a flash can
            // say, and the top of the channel rather than its foot is what a sky full of
            // lightning is lit from.
            let direction = (top - camera).normalize_or_zero();
            self.flash = Some(Flash {
                strength: 1.0,
                direction: if direction == Vec3::ZERO {
                    Vec3::Y
                } else {
                    direction
                },
                frames_left: self.flash_frames,
            });
        }
    }

    /// Walks the clock and the transitions on by `seconds` without deciding anything.
    ///
    /// What a correction is put through after it has been applied: a message describes the
    /// weather as it was when the server sent it, and by the time it arrives it is one trip's
    /// latency out of date. Applying it as if it were the present would hold a client a
    /// sixth of a second behind the server for the whole of a transition, which on the steep
    /// part of a two-minute storm is a visible difference in how wet the ground is.
    ///
    /// It advances nothing that is a decision: no gust is drawn (the gust is a hash of the
    /// tick, and this machine's tick has not moved) and no bolt is scheduled. It is the walk,
    /// not the step.
    pub fn fast_forward(&mut self, seconds: f32) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        if self.advance_time && self.day_length > 0.0 {
            self.time_of_day += 24.0 * seconds / self.day_length;
            while self.time_of_day >= 24.0 {
                self.time_of_day -= 24.0;
                self.date = self.date % 366 + 1;
            }
        }
        for transition in &mut self.fields {
            transition.advance(seconds);
        }
        if let Some(active) = self.active.as_mut() {
            active.elapsed = (active.elapsed + seconds).min(active.duration.max(0.0));
            if active.progress() >= 1.0 {
                self.previous = None;
            }
        }
    }

    /// Queues a bolt the server drew, to fire on this machine's next tick.
    ///
    /// A strike carries the tick it was scheduled on, and on a lossy link a message for tick T
    /// routinely arrives after the client has simulated T. The choice here is to fire it late
    /// rather than to drop it: a bolt that flashes 150 ms after the server's is a bolt both
    /// players saw, and one that is silently discarded is a difference in what the game did.
    /// The tick travels with it, so the thunder's delay and the report both still name the
    /// tick the weather decided on rather than the tick the packet landed on.
    ///
    /// A bolt this machine has already fired — the same tick and the same seed — is ignored,
    /// so a message resent after a transition does not strike twice.
    pub fn receive_strike(&mut self, strike: LightningStrike) {
        let known = |list: &[LightningStrike]| {
            list.iter()
                .any(|s| s.tick == strike.tick && s.seed == strike.seed)
        };
        if known(&self.strikes) || known(&self.pending_strikes) {
            return;
        }
        self.pending_strikes.push(strike);
    }

    /// Bolts handed over that have not been fired yet.
    pub fn pending_strikes(&self) -> &[LightningStrike] {
        &self.pending_strikes
    }

    /// The whole state, for the network. `strikes` are the ones scheduled this tick; a caller
    /// that has been collecting them over several ticks replaces the field.
    pub fn state(&self) -> WeatherState {
        WeatherState {
            tick: self.tick,
            time_of_day: self.time_of_day,
            day_length: self.day_length,
            advance_time: self.advance_time,
            latitude: self.latitude,
            date: self.date,
            precipitation_kind: self.precipitation_kind,
            changes: self.changes,
            fields: self.fields,
            preset: self.preset_name.clone(),
            strikes: self.strikes.clone(),
            storms: Vec::new(),
            humidity: 0.0,
            forecast: None,
        }
    }

    /// Takes a state from the machine that owns the weather.
    ///
    /// The clock and the transitions are replaced outright rather than eased towards: the
    /// message *is* the truth about them, and a correction that crossfaded would be a second
    /// transition laid over the one the state already describes. What is not replaced is the
    /// tick, which is this machine's own clock, and the seed, which both machines got from the
    /// scene. Bolts go through [`Weather::receive_strike`], so one that arrives late still
    /// fires.
    ///
    /// The look a named preset carries is not here: the name is, and the receiver loads the
    /// same `*.weather.ron` from its own assets. The alternative would be to send a render
    /// profile down the wire every second.
    pub fn apply_state(&mut self, state: &WeatherState) {
        self.time_of_day = if state.time_of_day.is_finite() {
            state.time_of_day.rem_euclid(24.0)
        } else {
            self.time_of_day
        };
        self.day_length = if state.day_length.is_finite() {
            state.day_length.max(0.0)
        } else {
            self.day_length
        };
        self.advance_time = state.advance_time;
        self.latitude = if state.latitude.is_finite() {
            state.latitude.clamp(-90.0, 90.0)
        } else {
            self.latitude
        };
        self.date = state.date.clamp(1, 366);
        self.precipitation_kind = state.precipitation_kind;
        for (slot, transition) in self.fields.iter_mut().zip(state.fields) {
            *slot = Transition::restore(
                transition.current(),
                transition.start(),
                transition.target(),
                transition.elapsed(),
                transition.duration(),
            );
        }
        self.preset_name = state.preset.clone();
        for &strike in &state.strikes {
            self.receive_strike(strike);
        }
        // Last, because loading a preset's look bumps the counter and this is the sender's.
        self.changes = state.changes;
    }

    /// At most one bolt a tick, drawn from this tick's own stream.
    ///
    /// One a tick rather than a proper Poisson draw: at 60 Hz the cap is 3600 strikes a minute
    /// and the rate a storm asks for is tens, so the two are the same distribution to any
    /// accuracy that matters, and "did it strike this tick" is one comparison that cannot
    /// consume a variable number of draws and desynchronise the stream.
    fn schedule_lightning(&mut self, step: f32, tick: u64, camera: Vec3) {
        let rate = self.lightning_rate();
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        let mut mix = Mix::new(&[self.seed, DOMAIN_LIGHTNING, tick]);
        let chance = rate * step / 60.0;
        if mix.unit() >= chance {
            return;
        }
        let angle = mix.unit() * std::f32::consts::TAU;
        // The square root spreads the bolts evenly over the disc rather than crowding them
        // around the camera.
        let radius = STRIKE_RADIUS * mix.unit().sqrt();
        self.strikes.push(LightningStrike {
            tick,
            position: camera + Vec3::new(radius * angle.cos(), 0.0, radius * angle.sin()),
            seed: mix.next(),
        });
    }

    /// Where the sun is: a unit vector from the ground towards it.
    pub fn sun_direction(&self) -> Vec3 {
        sun_direction(self.time_of_day, self.latitude, self.date)
    }

    /// Where the moon is, under the simple model at [`moon_direction`].
    pub fn moon_direction(&self) -> Vec3 {
        moon_direction(self.time_of_day, self.latitude, self.date)
    }

    /// Degrees the sun is above the horizon; negative below it.
    pub fn sun_elevation_degrees(&self) -> f32 {
        self.sun_direction().y.clamp(-1.0, 1.0).asin().to_degrees()
    }

    /// A hash of the exact bits of every field and of the tick: what the game report carries.
    ///
    /// The bits rather than the values, because two runs that agree to a bit are the only ones
    /// that agree at all -- a weather that differs in the last place of the wind speed is a
    /// weather that will differ in the first place of it a minute later. FNV-1a over a fixed
    /// order, with no map anywhere near it.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bits: u64| {
            for byte in bits.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        eat(self.tick);
        eat(u64::from(self.time_of_day.to_bits()));
        eat(u64::from(self.day_length.to_bits()));
        eat(u64::from(self.latitude.to_bits()));
        eat(u64::from(self.date));
        eat(u64::from(self.advance_time));
        eat(u64::from(self.precipitation_kind.index()));
        eat(u64::from(self.gust.to_bits()));
        // What the last bolt left behind. These outlive the tick they were set on, so a run
        // that struck a bolt and a run that did not go on differing for three seconds after
        // the strike itself has left `strikes` -- which is exactly what a hash is for.
        eat(u64::from(self.gust_spike.to_bits()));
        eat(u64::from(self.rain_pulse.to_bits()));
        eat(u64::from(self.flash.map_or(0, |flash| flash.frames_left)));
        for transition in &self.fields {
            for value in [
                transition.current,
                transition.start,
                transition.target,
                transition.elapsed,
                transition.duration,
            ] {
                eat(u64::from(value.to_bits()));
            }
        }
        // The weather at the camera, when the world's varies: absent, as it is in every scene
        // of presets alone, it adds nothing and the hash is the one it always was.
        if let Some(local) = &self.local {
            for value in local.values() {
                eat(u64::from(value.to_bits()));
            }
            eat(u64::from(local.kind.index()));
        }
        // This tick's bolts, so that lightning is part of parity rather than beside it.
        for strike in &self.strikes {
            eat(strike.tick);
            eat(strike.seed);
            for value in strike.position.to_array() {
                eat(u64::from(value.to_bits()));
            }
        }
        hash
    }
}

/// The index a field is stored, hashed and written at.
fn index(field: WeatherField) -> usize {
    match field {
        WeatherField::CloudCover => 0,
        WeatherField::PrecipitationIntensity => 1,
        WeatherField::Wetness => 2,
        WeatherField::SnowCover => 3,
        WeatherField::FogDensity => 4,
        WeatherField::WindDirection => 5,
        WeatherField::WindSpeed => 6,
        WeatherField::WindGustiness => 7,
        WeatherField::LightningRate => 8,
        WeatherField::Temperature => 9,
    }
}

/// The signed turn, at most half a circle, that takes `from` to `to` in degrees.
fn shortest_turn(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// This tick's gust, 0 to 1: value noise from the seeded stream, eased between draws.
fn gust_at(seed: u64, tick: u64) -> f32 {
    let step = tick / GUST_PERIOD_TICKS;
    let t = (tick % GUST_PERIOD_TICKS) as f32 / GUST_PERIOD_TICKS as f32;
    let at = |index: u64| Mix::new(&[seed, DOMAIN_GUST, index]).unit();
    let (a, b) = (at(step), at(step + 1));
    a + (b - a) * smoothstep(t)
}

/// The gust at a fractional tick, 0 to 1: [`gust_at`] between ticks, so a gust front can be
/// read where it is between two ticks' worth of travel. Equal to [`gust_at`] on whole ticks.
pub(crate) fn gust_at_time(seed: u64, tick: f64) -> f32 {
    let tick = tick.max(0.0);
    let period = GUST_PERIOD_TICKS as f64;
    let step = (tick / period).floor();
    let t = ((tick - step * period) / period) as f32;
    let at = |index: u64| Mix::new(&[seed, DOMAIN_GUST, index]).unit();
    let (a, b) = (at(step as u64), at(step as u64 + 1));
    a + (b - a) * smoothstep(t)
}

/// SplitMix64: a small, well-mixed generator whose sequence depends only on its seed.
///
/// A copy of the one `ackee_terrain::foliage` uses rather than a shared one, and deliberately
/// so: the two are separate streams whose sequences must never change, and sharing an
/// implementation would mean a tuning change to one silently reshuffling the other.
#[derive(Debug, Clone)]
pub(crate) struct Mix(u64);

impl Mix {
    pub(crate) fn new(parts: &[u64]) -> Self {
        let mut state = 0x243f_6a88_85a3_08d3u64;
        for &part in parts {
            state = split_mix(state ^ part);
        }
        Self(state)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        split_mix(self.0)
    }

    /// A float in [0, 1).
    pub(crate) fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn split_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The solar model: where the clock, the latitude and the date put the sun and the moon.
///
/// The arithmetic itself lives in [`ackee_scene::weather`], one crate below this one, because
/// `ackee_bake` places the sun for a time-of-day probe keyframe and cannot see the engine. It
/// is re-exported here under the names the engine's callers, the ABI and the book already use.
pub use ackee_scene::weather::{moon_direction, solar_declination, sun_direction};

/// The rotation a light shining from `direction` wants: it shines along -Z, so its forward is
/// the way *down* from the body.
fn light_rotation(direction: Vec3) -> Quat {
    Transform::default()
        .looking_to(-direction, Vec3::Y)
        .rotation
}

/// What the fixed-step weather system touches.
///
/// It is a parallel system because it can say exactly that: three resources and a read of the
/// active camera's transform, which is everything it needs to advance a state that belongs to
/// nobody else. Nothing in the fixed step writes [`Weather`] or the wind, so it runs beside
/// the interpolation and the network input rather than after them.
pub fn weather_access() -> SystemAccess {
    SystemAccess::new()
        .reads::<Transform>()
        .reads::<Camera>()
        .resource::<FixedTime>()
        .resource_mut::<Weather>()
        .resource_mut::<crate::simulation::Wind>()
        .resource_mut::<crate::audio::Ambience>()
}

/// Advances the weather one fixed step and writes the wind every soft body reads.
///
/// The wind is pushed rather than pulled so that hair, cloth, foliage and particles go on
/// reading the one `Wind` resource they always read: a scene with weather has its wind driven
/// every tick, and a scene without weather has whatever set it last, which is what it had
/// before there was weather at all.
pub fn update_weather(view: &mut impl WorldView) {
    let Some(fixed) = view.resource::<FixedTime>() else {
        return;
    };
    let (step, tick) = (fixed.step_secs(), fixed.tick());
    if view.resource::<Weather>().is_none() {
        return;
    }
    let camera = view
        .query::<(&Transform, &Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(transform, _)| transform.translation);
    let Some(weather) = view.resource_mut::<Weather>() else {
        return;
    };
    weather.advance(step, tick, camera);
    let wind = weather.wind_vector();
    let ambience = ambience_inputs(weather);
    if let Some(current) = view.resource_mut::<crate::simulation::Wind>() {
        current.0 = wind;
    }
    if let Some(current) = view.resource_mut::<crate::audio::Ambience>() {
        current.inputs = ambience;
    }
}

/// How loud the wind, rain and snow beds should be for this state.
///
/// A gale is taken to be [`AMBIENCE_FULL_WIND`] metres a second, which is where the wind bed
/// stops getting louder; the precipitation beds follow the intensity of whichever kind is
/// falling, so a change from rain to snow crossfades the two rather than playing both.
pub fn ambience_inputs(weather: &Weather) -> crate::audio::AmbienceInputs {
    let intensity = weather.precipitation_intensity().clamp(0.0, 1.0);
    // Each kind plays its own bed (Phase 53c): rain the rain's, snow the snow's, and sleet,
    // hail, dust and ash theirs rather than a share of the rain's and the snow's.
    let mut inputs = crate::audio::AmbienceInputs {
        wind: (weather.wind_speed() / AMBIENCE_FULL_WIND).clamp(0.0, 1.0),
        ..Default::default()
    };
    let slot = match weather.falling_kind() {
        PrecipitationKind::Rain | PrecipitationKind::Auto => &mut inputs.rain,
        PrecipitationKind::Snow => &mut inputs.snow,
        PrecipitationKind::Sleet => &mut inputs.sleet,
        PrecipitationKind::Hail => &mut inputs.hail,
        PrecipitationKind::Dust => &mut inputs.dust,
        PrecipitationKind::Ash => &mut inputs.ash,
    };
    *slot = intensity;
    inputs
}

/// The wind speed, in metres a second, at which the wind's ambience bed is at full volume.
pub const AMBIENCE_FULL_WIND: f32 = 15.0;

// ----- Events ------------------------------------------------------------------------------

/// The pseudo-component weather events are published under, as physics contacts are published
/// under [`crate::game::PHYSICS_EVENTS`].
///
/// The weather is a resource and has no entity, so there is no component to declare the events
/// on and nothing for a handler to hang off. A made-up component name is what the event
/// registry already understands (a graph handler names the component and the event), and it
/// costs nothing: `weather.WeatherChanged` reads the way `physics.CollisionBegin` does.
pub const WEATHER_EVENTS: &str = "weather";

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeatherEventKind {
    /// Gameplay asked for something different: a target set, a field snapped, a preset
    /// applied, the clock moved. Raised on the edge, not every tick.
    Changed,
    /// A bolt came down.
    Lightning,
}

impl WeatherEventKind {
    /// The name the event registry and the graph nodes know it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Changed => "WeatherChanged",
            Self::Lightning => "Lightning",
        }
    }

    /// The number the ABI carries it as.
    pub fn code(self) -> u32 {
        match self {
            Self::Changed => 0,
            Self::Lightning => 1,
        }
    }
}

/// One thing the weather did this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherEvent {
    pub kind: WeatherEventKind,
    /// Where a bolt came down; the origin for a change, which happens nowhere in particular.
    pub position: Vec3,
    /// Metres from the active camera to `position`, which is where thunder is heard from.
    /// Zero for a change.
    pub distance: f32,
    /// The fixed tick the weather decided on it, which for a bolt replayed late on a client is
    /// the server's tick rather than the one it fired on.
    pub tick: u64,
}

/// This tick's weather events, for native components to poll.
///
/// Native components are **not** called back. That is the same choice the animation events
/// made, for the same reason (see `ackee_script_api::AckeeApi::animation_event_count`): a
/// callback pushed at gameplay would arrive in whatever order the modules happened to be
/// loaded in, and a count and an index are the same in every language and on every run. So
/// this list stands for the whole fixed step, whatever reads it, and is rebuilt at the start
/// of the next one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeatherEvents {
    events: Vec<WeatherEvent>,
}

impl WeatherEvents {
    pub fn events(&self) -> &[WeatherEvent] {
        &self.events
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<WeatherEvent> {
        self.events.get(index).copied()
    }
}

/// The change counter the events system last raised `WeatherChanged` for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LastChange(u64);

/// Fixed update, straight after [`update_weather`]: works out this tick's events, leaves them
/// where native components can poll them, and publishes them to the graphs.
///
/// Weather has no entity of its own, so a graph event cannot be delivered to "the entity it
/// happened to". It is delivered instead to **every scripted entity**: a bolt of lightning has
/// touched everyone, and the dispatch only runs the handlers that exist, so the cost of an
/// entity that ignores the weather is one queued event rather than a call. `Lightning`'s
/// distance is measured from each entity in turn, because a bolt a kilometre from the player
/// is the same bolt at the feet of whoever is standing under it.
///
/// Native Rust and C++ components are **not** delivered to at all: they poll
/// [`WeatherEvents`], for the reason the animation events are polled and because there is no
/// entity for a callback to arrive on. See `ackee_script_api::AckeeApi::weather_event_count`.
pub fn update_weather_events(world: &mut World) {
    let Some(weather) = world.resource::<Weather>() else {
        world.remove_resource::<WeatherEvents>();
        return;
    };
    let tick = weather.tick();
    let changes = weather.changes();
    let strikes = weather.strikes.clone();
    let camera = world
        .query_ref::<(&Transform, &Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(transform, _)| transform.translation);
    let last = world.resource::<LastChange>().copied().unwrap_or_default();
    let mut events = Vec::new();
    if last.0 != changes {
        events.push(WeatherEvent {
            kind: WeatherEventKind::Changed,
            position: Vec3::ZERO,
            distance: 0.0,
            tick,
        });
    }
    for strike in &strikes {
        events.push(WeatherEvent {
            kind: WeatherEventKind::Lightning,
            position: strike.position,
            distance: camera.distance(strike.position),
            tick: strike.tick,
        });
    }
    world.insert_resource(LastChange(changes));
    world.insert_resource(WeatherEvents {
        events: events.clone(),
    });
    if events.is_empty() || world.resource::<ScriptHost>().is_none() {
        return;
    }
    world.resource_scope::<ScriptHost, _>(|world, host| {
        let mut published = Vec::new();
        for event in &events {
            let name = event.kind.name();
            for entity in host.scripted_entities(world) {
                let args = match event.kind {
                    WeatherEventKind::Changed => Vec::new(),
                    WeatherEventKind::Lightning => {
                        let here = ackee_scene::hierarchy::world_transform(world, entity)
                            .map_or(Vec3::ZERO, |t| t.translation);
                        vec![
                            PropertyValue::Vec3(event.position.to_array()),
                            PropertyValue::F32(here.distance(event.position)),
                        ]
                    }
                };
                published.push(ackee_script_host::ScriptEvent {
                    entity,
                    component: WEATHER_EVENTS.to_owned(),
                    name: name.to_owned(),
                    args,
                });
            }
        }
        if !published.is_empty() {
            host.publish(published);
        }
    });
}

// ----- The ABI 1.15 bridge -----------------------------------------------------------------

/// The engine's weather, clock and looping sounds, as the ABI 1.15 calls reach them.
///
/// It holds nothing: everything it needs is in the world, which is what keeps two worlds
/// running in the same process from sharing anything through the bridge.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineWeather;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.weather_api().is_none() {
        host.set_weather_api(Some(Box::new(EngineWeather)));
    }
}

/// Whether this machine may change the weather, and a warning where it may not.
///
/// The warning rather than a silent `false`: a client calling `weather_set` is not a mistake
/// the ABI can distinguish from a game that forgot which machine it was on, and a storm that
/// silently does not arrive is a bug that takes an afternoon to find.
fn may_set(world: &World, what: &str) -> bool {
    match world.resource::<Weather>() {
        Some(weather) if weather.has_authority() => true,
        Some(_) => {
            ackee_core::log::warn!(
                %what,
                "only the server or a standalone game sets the weather; ask the server with an RPC"
            );
            false
        }
        None => false,
    }
}

impl ackee_script_host::WeatherApi for EngineWeather {
    fn weather(&self, world: &World) -> Option<ackee_script_host::WeatherValues> {
        let weather = world.resource::<Weather>()?;
        Some(ackee_script_host::WeatherValues {
            time_of_day: weather.time_of_day,
            day_length: weather.day_length,
            latitude: weather.latitude,
            date: weather.date,
            rain: weather.precipitation_kind == PrecipitationKind::Rain,
            fields: WEATHER_FIELDS.map(|field| weather.field(field)),
        })
    }

    fn set_weather(
        &self,
        world: &mut World,
        targets: &ackee_script_host::WeatherValues,
        seconds: f32,
    ) -> bool {
        if !may_set(world, "the weather") {
            return false;
        }
        let Some(weather) = world.resource_mut::<Weather>() else {
            return false;
        };
        weather.time_of_day = targets.time_of_day.rem_euclid(24.0);
        weather.day_length = targets.day_length.max(0.0);
        weather.latitude = targets.latitude.clamp(-90.0, 90.0);
        weather.date = targets.date.clamp(1, 366);
        weather.precipitation_kind = if targets.rain {
            PrecipitationKind::Rain
        } else {
            PrecipitationKind::Snow
        };
        for (field, value) in WEATHER_FIELDS.iter().zip(targets.fields) {
            weather.set_target(*field, value, seconds);
        }
        true
    }

    fn set_preset(&self, world: &mut World, name: &str, seconds: f32) -> bool {
        if !may_set(world, "a weather preset") {
            return false;
        }
        match apply_preset_named(world, name, seconds) {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, %name, "cannot apply that weather preset");
                false
            }
        }
    }

    fn set_time_of_day(&self, world: &mut World, hours: f32) -> bool {
        if !may_set(world, "the time of day") {
            return false;
        }
        match world.resource_mut::<Weather>() {
            Some(weather) => {
                weather.set_time_of_day(hours);
                true
            }
            None => false,
        }
    }

    fn sun_direction(&self, world: &World) -> Option<[f32; 3]> {
        Some(world.resource::<Weather>()?.sun_direction().to_array())
    }

    fn weather_events(&self, world: &World) -> Vec<ackee_script_host::WeatherEventValues> {
        world
            .resource::<WeatherEvents>()
            .map(|events| {
                events
                    .events()
                    .iter()
                    .map(|event| ackee_script_host::WeatherEventValues {
                        kind: event.kind.code(),
                        position: event.position.to_array(),
                        distance: event.distance,
                        tick: event.tick,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn play_loop(&self, world: &mut World, path: &str, volume: f32) -> u32 {
        crate::audio::play_loop(world, path, volume).0
    }

    fn set_loop_volume(&self, world: &mut World, handle: u32, volume: f32) {
        crate::audio::set_volume(world, crate::audio::SoundHandle(handle), volume);
    }

    fn stop_loop(&self, world: &mut World, handle: u32, seconds: f32) {
        crate::audio::stop(world, crate::audio::SoundHandle(handle), seconds);
    }

    fn weather_at(
        &self,
        world: &World,
        at: [f32; 3],
    ) -> Option<ackee_script_host::WeatherSampleValues> {
        crate::weather_map::weather_at(world, Vec3::from_array(at)).map(|s| sample_values(&s))
    }

    fn deep_snow_resistance(&self, world: &World, at: [f32; 3]) -> f32 {
        world
            .resource::<crate::surface::SurfaceGrid>()
            .map_or(0.0, |grid| grid.deep_snow_resistance_at(at[0], at[2]))
    }

    fn deep_snow_depth(&self, world: &World, at: [f32; 3]) -> f32 {
        world
            .resource::<crate::surface::SurfaceGrid>()
            .map_or(0.0, |grid| grid.deep_snow_at(at[0], at[2]))
    }

    fn mud(&self, world: &World, at: [f32; 3]) -> f32 {
        world
            .resource::<crate::surface::SurfaceGrid>()
            .map_or(0.0, |grid| grid.mud_at(at[0], at[2]))
    }

    fn weather_for(
        &self,
        world: &World,
        entity: ackee_ecs::Entity,
    ) -> Option<ackee_script_host::WeatherSampleValues> {
        crate::weather_map::weather_for(world, entity).map(|s| sample_values(&s))
    }

    fn storm_spawn(
        &self,
        world: &mut World,
        x: f32,
        z: f32,
        cell: ackee_scene::weather_map::StormCellDesc,
    ) -> u64 {
        if !may_set(world, "a storm") {
            return 0;
        }
        world
            .resource_mut::<crate::weather_map::WeatherMap>()
            .map_or(0, |map| map.spawn_storm(x, z, cell))
    }

    fn storms(&self, world: &World) -> Vec<ackee_script_host::StormValues> {
        world
            .resource::<crate::weather_map::WeatherMap>()
            .map(|map| {
                map.storms
                    .iter()
                    .map(|s| ackee_script_host::StormValues {
                        id: s.id,
                        x: s.position[0],
                        z: s.position[1],
                        age: s.age,
                        strength: s.desc.strength(s.age),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn forecast_set(&self, world: &mut World, path: &str) -> bool {
        if !may_set(world, "the forecast") {
            return false;
        }
        if path.is_empty() {
            if let Some(map) = world.resource_mut::<crate::weather_map::WeatherMap>() {
                map.forecast = None;
            }
            return true;
        }
        let root = world
            .resource::<crate::game::GameAssets>()
            .map(|assets| assets.root.clone())
            .unwrap_or_default();
        match crate::weather_map::start_forecast(world, &root, path) {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, %path, "the forecast did not load");
                false
            }
        }
    }

    fn season(&self, world: &World) -> Option<ackee_script_host::SeasonValues> {
        let weather = world.resource::<Weather>()?;
        let (season, progress) = crate::weather_map::season(weather.date, weather.latitude);
        Some(ackee_script_host::SeasonValues {
            season,
            progress,
            warmth: crate::weather_map::season_warmth(weather.date, weather.latitude),
        })
    }

    fn set_lens_drops(&self, world: &mut World, enabled: bool) {
        crate::weather_map::set_lens_drops(world, enabled);
    }

    fn lens_drops(&self, world: &World) -> bool {
        crate::weather_map::lens_drops_enabled(world)
    }
}

/// The sun's own intensity and colour, kept for as long as a flash is overriding them.
///
/// Kept rather than recomputed: a scene is free to animate its sun, and "put it back to what
/// the scene file said" would quietly undo whatever gameplay had done to it in the two ticks
/// the flash was in force. What went in comes back out, to the bit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SunBeforeFlash {
    entity: ackee_ecs::Entity,
    intensity: f32,
    color: [f32; 3],
}

/// Turns every light flagged `sun` or `moon` to where the clock puts its body, and lends the
/// sun to a bolt of lightning for as long as one is flashing.
///
/// A post-update system, before the transforms are propagated, so that the rotation written
/// here is the one the frame draws with and the shadow cascades are fitted to. The rotation is
/// the entity's own: a sun is expected to be a root entity, and one parented to something else
/// is turned in its parent's space, which is almost certainly not what was meant.
///
/// The colour and the intensity are left exactly as the scene wrote them, except while a bolt
/// is flashing. What the sun *is* belongs to the scene; where it is belongs to the clock.
/// Below the horizon the renderer fades the light out ([`ackee_render::horizon_fade`]) rather
/// than this system zeroing it, so nothing here has to remember what the intensity was before
/// it set it.
///
/// # The flash
///
/// For [`ackee_scene::format::WeatherDesc::flash_frames`] ticks after a strike the sun stands
/// in for the bolt: its rotation is slerped from where the clock put it towards the bolt's
/// direction, its intensity gains [`FLASH_INTENSITY`] and its colour is mixed towards
/// [`FLASH_COLOUR`], all scaled by [`Flash::strength`]. It is done *here*, from the value
/// [`Weather::flash`] publishes, rather than by the fixed step writing the light: this system
/// rewrites the rotation every frame, so anything the fixed step wrote into it would be gone
/// by the time the frame drew. What the sun was is put back bit for bit on the first frame
/// after the flash (`SunBeforeFlash`).
pub fn update_sun_and_moon(world: &mut World) {
    let Some(weather) = world.resource::<Weather>() else {
        return;
    };
    let sun = light_rotation(weather.sun_direction());
    let moon = light_rotation(weather.moon_direction());
    let flash = weather.flash();
    match (flash, world.resource::<SunBeforeFlash>().copied()) {
        // The first frame of a flash: remember what it is lending.
        (Some(_), None) => {
            let found = world
                .query_ref::<(ackee_ecs::Entity, &DirectionalLight)>()
                .find(|(_, light)| light.sun)
                .map(|(entity, light)| SunBeforeFlash {
                    entity,
                    intensity: light.intensity,
                    color: light.color,
                });
            if let Some(found) = found {
                world.insert_resource(found);
            }
        }
        // The first frame after one: give it back.
        (None, Some(saved)) => {
            if let Some(light) = world.get_mut::<DirectionalLight>(saved.entity) {
                light.intensity = saved.intensity;
                light.color = saved.color;
            }
            world.remove_resource::<SunBeforeFlash>();
        }
        _ => {}
    }
    let lit = flash.zip(world.resource::<SunBeforeFlash>().copied());
    for (entity, transform, light) in
        world.query::<(ackee_ecs::Entity, &mut Transform, &mut DirectionalLight)>()
    {
        if light.sun {
            transform.rotation = sun;
            // Only the light the flash borrowed, so a scene with two suns does not have both
            // of them restored from one saved value.
            if let Some((flash, before)) = lit.filter(|(_, before)| before.entity == entity) {
                transform.rotation = sun.slerp(light_rotation(flash.direction), flash.strength);
                light.intensity = before.intensity + FLASH_INTENSITY * flash.strength;
                light.color = std::array::from_fn(|i| {
                    before.color[i] + (FLASH_COLOUR[i] - before.color[i]) * flash.strength
                });
            }
        } else if light.moon {
            transform.rotation = moon;
        }
    }
}

/// Loads a `*.weather.ron` preset and applies it, recording its name for the save.
///
/// `name` is a bare preset name (`storm`), which is looked for in `content/weather` beside the
/// assets and above them, or a path relative to the asset directory. Returns what went wrong
/// rather than logging it, because gameplay asking for a preset that is not there wants an
/// answer.
pub fn apply_preset_named(world: &mut World, name: &str, seconds: f32) -> Result<(), String> {
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    let preset = ackee_scene::weather::load_preset(&root, name)?;
    let Some(weather) = world.resource_mut::<Weather>() else {
        return Err("this scene has no weather to set".to_owned());
    };
    weather.apply_preset(&preset, seconds);
    weather.set_preset_name(Some(name.to_owned()));
    Ok(())
}

/// Applies a preset by name over its own `transition` (a forecast entry that names none).
pub fn apply_preset_named_own(world: &mut World, name: &str) -> Result<(), String> {
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    let preset = ackee_scene::weather::load_preset(&root, name)?;
    apply_preset_named(world, name, preset.transition)
}

/// Puts the weather a scene described into the world, with the scene's seed and asset root.
///
/// Also the wind: the weather owns it from here, and the resource has to exist before the
/// fixed step runs because a parallel system can declare a resource but not create one.
pub fn insert_weather(world: &mut World, desc: &WeatherDesc, seed: u32, asset_root: &Path) {
    let mut weather = Weather::from_desc(desc, seed);
    if let Some(name) = desc.preset.clone() {
        match ackee_scene::weather::load_preset(asset_root, &name) {
            // A save's state is already the preset's, so only the look goes back on; a
            // hand-written scene takes the whole preset, snapped rather than eased, because a
            // scene opens in its weather rather than arriving at it.
            Ok(preset) if desc.preset_applied => weather.apply_preset_look(&preset),
            Ok(preset) => weather.apply_preset(&preset, 0.0),
            Err(error) => ackee_core::log::error!(%error, "cannot load the scene's weather preset"),
        }
        weather.set_preset_name(Some(name));
    }
    let wind = weather.wind_vector();
    world.insert_resource(weather);
    crate::simulation::set_wind(world, wind);
    // The map over it (Phase 53): a climate if the scene has one, and its forecast.
    world.insert_resource(crate::weather_map::WeatherMap::new(desc.climate));
    if let Some(path) = desc.forecast.as_deref()
        && let Err(error) = crate::weather_map::start_forecast(world, asset_root, path)
    {
        ackee_core::log::error!(%error, "cannot load the scene's forecast");
    }
}

/// A sample of the weather over the world as the ABI's bridge carries it.
fn sample_values(
    sample: &crate::weather_map::WeatherSample,
) -> ackee_script_host::WeatherSampleValues {
    let v = sample.values();
    ackee_script_host::WeatherSampleValues {
        values: [
            v[0],
            v[1],
            v[2],
            v[3],
            v[4],
            v[5],
            v[6],
            v[7],
            v[8],
            sample.visibility(),
        ],
        kind: u32::from(sample.falling().index()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transition_eases_from_where_it_was_to_where_it_is_sent() {
        let mut weather = Weather::default();
        weather.snap(WeatherField::CloudCover, 0.0);
        weather.set_target(WeatherField::CloudCover, 1.0, 1.0);
        for _ in 0..30 {
            weather.advance(1.0 / 60.0, 0, Vec3::ZERO);
        }
        let half = weather.cloud_cover();
        assert!(
            (half - 0.5).abs() < 0.02,
            "smoothstep is symmetric, so half way through is half way there: {half}"
        );
        // One tick past the hour: sixty steps of a sixtieth do not add up to exactly one in
        // binary, and a transition arrives when the clock says so rather than when the
        // arithmetic would have liked to.
        for _ in 0..31 {
            weather.advance(1.0 / 60.0, 0, Vec3::ZERO);
        }
        assert_eq!(weather.cloud_cover(), 1.0, "and it arrives exactly");
        assert!(!weather.transition(WeatherField::CloudCover).moving());
    }

    #[test]
    fn a_zero_second_target_is_a_snap() {
        let mut weather = Weather::default();
        weather.set_target(WeatherField::Temperature, -8.0, 0.0);
        assert_eq!(weather.temperature(), -8.0);
    }

    #[test]
    fn a_bearing_turns_the_short_way_round() {
        assert_eq!(shortest_turn(350.0, 10.0), 20.0);
        assert_eq!(shortest_turn(10.0, 350.0), -20.0);
        let mut weather = Weather::default();
        weather.snap(WeatherField::WindDirection, 350.0);
        weather.set_target(WeatherField::WindDirection, 10.0, 1.0);
        assert_eq!(
            weather.transition(WeatherField::WindDirection).target(),
            370.0
        );
        for _ in 0..61 {
            weather.advance(1.0 / 60.0, 0, Vec3::ZERO);
        }
        assert_eq!(
            weather.wind_direction(),
            10.0,
            "and is wrapped back on arrival"
        );
    }

    #[test]
    fn the_wind_vector_points_the_way_the_bearing_says() {
        let mut weather = Weather::default();
        weather.snap(WeatherField::WindSpeed, 10.0);
        weather.snap(WeatherField::WindDirection, 90.0);
        let east = weather.wind_vector();
        assert!((east.x - 10.0).abs() < 1e-4, "{east:?}");
        assert!(east.z.abs() < 1e-4, "{east:?}");
        weather.snap(WeatherField::WindDirection, 0.0);
        let north = weather.wind_vector();
        assert!((north.z + 10.0).abs() < 1e-4, "{north:?}");
    }

    #[test]
    fn the_split_mix_stream_depends_only_on_its_parts() {
        let draw = |parts: &[u64]| {
            let mut mix = Mix::new(parts);
            [mix.next(), mix.next(), mix.next()]
        };
        assert_eq!(draw(&[7, 1, 2]), draw(&[7, 1, 2]));
        assert_ne!(draw(&[7, 1, 2]), draw(&[7, 1, 3]));
        assert_ne!(
            draw(&[7, DOMAIN_GUST, 1]),
            draw(&[7, DOMAIN_LIGHTNING, 1]),
            "the domains keep the two streams apart"
        );
        let mut mix = Mix::new(&[1, 2]);
        for _ in 0..1000 {
            let unit = mix.unit();
            assert!((0.0..1.0).contains(&unit), "{unit}");
        }
    }

    #[test]
    fn the_gust_is_smooth_and_never_below_zero() {
        let mut weather = Weather::default();
        weather.snap(WeatherField::WindSpeed, 10.0);
        weather.snap(WeatherField::WindGustiness, 1.0);
        let mut previous = 0.0;
        for tick in 0..600 {
            weather.advance(1.0 / 60.0, tick, Vec3::ZERO);
            let gust = weather.gust();
            assert!(gust >= 0.0, "a gust is a push, not a pull: {gust}");
            assert!(gust <= 10.0, "and at most the gustiness times the speed");
            if tick > 0 {
                assert!(
                    (gust - previous).abs() < 1.0,
                    "value noise does not jump: {previous} to {gust}"
                );
            }
            previous = gust;
        }
    }

    #[test]
    fn solar_noon_on_the_equinox_is_ninety_degrees_minus_the_latitude() {
        for latitude in [0.0, 30.0, 60.0, -45.0] {
            let direction = sun_direction(12.0, latitude, 80);
            let elevation = direction.y.clamp(-1.0, 1.0).asin().to_degrees();
            assert!(
                (elevation - (90.0 - latitude.abs())).abs() < 0.1,
                "at {latitude} degrees the sun should reach {}, not {elevation}",
                90.0 - latitude.abs()
            );
        }
    }

    #[test]
    fn the_sun_rises_in_the_east_and_sets_in_the_west() {
        let morning = sun_direction(8.0, 45.0, 80);
        let evening = sun_direction(16.0, 45.0, 80);
        assert!(
            morning.x > 0.0,
            "the morning sun is to the east: {morning:?}"
        );
        assert!(
            evening.x < 0.0,
            "and the evening sun to the west: {evening:?}"
        );
        assert!(morning.y > 0.0 && evening.y > 0.0, "both are up");
        let midnight = sun_direction(0.0, 45.0, 80);
        assert!(midnight.y < 0.0, "and midnight is not: {midnight:?}");
    }

    #[test]
    fn a_full_moon_is_up_at_midnight() {
        // The model's epoch, the start of day 1, is a full moon: the one night the crude model
        // is meant to be right about.
        let moon = moon_direction(0.0, 45.0, 1);
        let sun = sun_direction(0.0, 45.0, 1);
        assert!(sun.y < 0.0, "midnight: {sun:?}");
        assert!(moon.y > 0.0, "a full moon is opposite it: {moon:?}");
        // And a fortnight later, at a new moon, it is down with the sun.
        let new = moon_direction(
            0.0,
            45.0,
            1 + (ackee_scene::weather::SYNODIC_MONTH / 2.0) as u32,
        );
        assert!(new.y < 0.0, "a new moon keeps the sun's hours: {new:?}");
    }

    #[test]
    fn a_light_is_turned_to_shine_down_from_the_body() {
        let up = light_rotation(Vec3::Y);
        let forward = Transform {
            rotation: up,
            ..Default::default()
        }
        .forward();
        assert!(
            (forward - Vec3::NEG_Y).length() < 1e-5,
            "a sun overhead shines straight down: {forward:?}"
        );
    }

    #[test]
    fn a_storm_strikes_the_same_ticks_in_two_runs_and_never_twice_a_tick() {
        let run = || {
            let mut weather = Weather::default();
            weather.snap(WeatherField::LightningRate, 60.0);
            let mut strikes = Vec::new();
            for tick in 0..10_000 {
                weather.advance(1.0 / 60.0, tick, Vec3::ZERO);
                assert!(weather.strikes.len() <= 1);
                strikes.extend(weather.strikes.iter().copied());
            }
            strikes
        };
        let first = run();
        assert!(!first.is_empty(), "a storm at a strike a second strikes");
        assert_eq!(first.len(), run().len());
        assert!(
            first
                .iter()
                .zip(run())
                .all(|(a, b)| a.tick == b.tick && a.seed == b.seed && a.position == b.position)
        );
        assert!(
            first
                .iter()
                .all(|strike| strike.position.length() <= STRIKE_RADIUS + 1e-3),
            "and every bolt lands inside the radius"
        );
    }

    /// The whole point of the transitions list in the format: a save catches what was moving.
    #[test]
    fn a_state_caught_mid_transition_round_trips_through_the_description() {
        let mut weather = Weather::default();
        weather.snap(WeatherField::CloudCover, 0.2);
        weather.set_target(WeatherField::CloudCover, 0.9, 30.0);
        weather.set_target(WeatherField::WindSpeed, 14.0, 2.0);
        for tick in 0..300 {
            weather.advance(1.0 / 60.0, tick, Vec3::ZERO);
        }
        let desc = weather.to_desc();
        assert_eq!(
            desc.transitions.len(),
            1,
            "the wind arrived, the cloud has not"
        );
        let again = Weather::from_desc(&desc, weather.seed() as u32);
        assert_eq!(again.cloud_cover(), weather.cloud_cover());
        assert_eq!(
            again.transition(WeatherField::CloudCover),
            weather.transition(WeatherField::CloudCover)
        );
        assert_eq!(again.wind_speed(), weather.wind_speed());
    }
}
