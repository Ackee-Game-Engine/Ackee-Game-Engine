//! The weather over the world (Phase 53a–c): the global weather as the base of a field, with
//! volumes laid over it, storm cells drifting across it, a forecast driving it over days, and
//! a climate that makes the temperature follow the clock, the season and the altitude.
//!
//! [`weather_at`] answers for any point; the [`Weather`] resource's accessors answer for the
//! camera, because every tick [`update_map`] samples the field there and hands it to
//! [`Weather::set_local`]. A scene with presets alone has an empty map, never sets a local
//! sample, and so reads and hashes the global fields exactly as it did before there was a map.
//!
//! The rules of ADR 0045 hold: the map advances on the fixed step, every draw is seeded by
//! `[scene seed, domain, slot]`, its state is hashed into the report, and a server sends the
//! storms (never a grid) to its clients.
//!
//! **Who feels a volume (Phase 54a).** A volume with `affects` is felt only by those whose
//! gameplay tags match it. [`weather_for`] samples the field at an entity with its tags; every
//! other question ([`weather_at`], the camera's local weather, the surface grid, the wind) is
//! asked for a place, which has no tags, so a volume that asks for a tag leaves it alone and
//! one that only excludes (`!Status.Sheltered`) applies there as any volume does.

use std::path::Path;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
use ackee_scene::format::PrecipitationKindDesc as PrecipitationKind;
use ackee_scene::gameplay::rules::tags::TagSet;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::weather_map::{
    ClimateDesc, ForecastDesc, StormCellDesc, WeatherOverrideDesc, WeatherVolumeDesc,
    WeatherVolumeShapeDesc,
};

use crate::weather::Weather;

/// The weather at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherSample {
    pub cloud_cover: f32,
    /// 0 stratus, 1 cumulus, 2 cumulonimbus, blended between.
    pub cloud_type: f32,
    /// How hard it falls, 0 to 1.
    pub precipitation: f32,
    /// What falls, as set: `Auto` until [`WeatherSample::falling`] resolves it.
    pub kind: PrecipitationKind,
    /// Degrees Celsius.
    pub temperature: f32,
    /// 0 to 1.
    pub humidity: f32,
    /// Degrees clockwise from north the wind blows towards.
    pub wind_direction: f32,
    /// Metres a second, before the gust.
    pub wind_speed: f32,
    pub fog_density: f32,
    /// Strikes a minute.
    pub lightning_rate: f32,
}

impl WeatherSample {
    /// The continuous values in a fixed order, for hashes.
    pub fn values(&self) -> [f32; 9] {
        [
            self.cloud_cover,
            self.cloud_type,
            self.precipitation,
            self.temperature,
            self.humidity,
            self.wind_direction,
            self.wind_speed,
            self.fog_density,
            self.lightning_rate,
        ]
    }

    /// What is actually falling: the kind at this temperature, and hail where a storm tower
    /// rains hard enough above freezing.
    pub fn falling(&self) -> PrecipitationKind {
        let kind = self.kind.at_temperature(self.temperature);
        if kind == PrecipitationKind::Rain && self.cloud_type > 1.7 && self.precipitation > 0.85 {
            PrecipitationKind::Hail
        } else {
            kind
        }
    }

    /// How far one can see, metres (see [`ackee_scene::format::visibility`]).
    pub fn visibility(&self) -> f32 {
        ackee_scene::format::visibility(self.fog_density)
    }

    /// The wind as a vector (north is −Z, east +X), without the gust.
    pub fn wind_vector(&self) -> Vec3 {
        let radians = self.wind_direction.to_radians();
        Vec3::new(radians.sin(), 0.0, -radians.cos()) * self.wind_speed
    }
}

/// A `weather_volume` section on an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherVolume(pub WeatherVolumeDesc);

impl Component for WeatherVolume {}

/// A `storm_cell` section on an entity: the storm it started, which it follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StormCellMarker {
    pub desc: StormCellDesc,
    /// The storm's id in the map, once it has one.
    pub storm: Option<u64>,
}

impl Component for StormCellMarker {}

/// A volume where it stands, as the map lays it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedVolume {
    pub desc: WeatherVolumeDesc,
    pub center: Vec3,
    pub rotation: ackee_core::math::Quat,
    /// The entity's bits, which order volumes of one priority.
    pub order: u64,
}

impl PlacedVolume {
    /// Whether whoever carries `tags` feels the volume (Phase 54a): always, without `affects`.
    pub fn applies_to(&self, tags: &TagSet) -> bool {
        self.desc.affects.is_empty() || self.desc.affects.matches(tags)
    }

    /// How much of the volume applies at `point`: 1 inside, fading to 0 over the falloff.
    pub fn weight(&self, point: Vec3) -> f32 {
        let local = self.rotation.inverse() * (point - self.center);
        let outside = match self.desc.shape {
            WeatherVolumeShapeDesc::Box { half_extents } => {
                let d = local.abs() - Vec3::from_array(half_extents);
                d.max(Vec3::ZERO).length()
            }
            WeatherVolumeShapeDesc::Sphere { radius } => (local.length() - radius).max(0.0),
        };
        if outside <= 0.0 {
            return 1.0;
        }
        let falloff = self.desc.falloff.max(0.0);
        if falloff <= 0.0 {
            return 0.0;
        }
        let t = (1.0 - outside / falloff).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// A storm cell in the sky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StormCell {
    pub id: u64,
    pub desc: StormCellDesc,
    /// World X, Z of its centre.
    pub position: [f32; 2],
    /// Seconds since it was born.
    pub age: f32,
}

impl StormCell {
    /// How much of the storm is at `point`: its build times a smooth disc, 0 to 1.
    pub fn weight(&self, x: f32, z: f32) -> f32 {
        let (dx, dz) = (x - self.position[0], z - self.position[1]);
        let r2 = (dx * dx + dz * dz) / (self.desc.radius.max(1.0) * self.desc.radius.max(1.0));
        if r2 >= 1.0 {
            return 0.0;
        }
        let disc = (1.0 - r2) * (1.0 - r2);
        disc * self.desc.strength(self.age)
    }

    pub fn alive(&self) -> bool {
        self.age < self.desc.lifetime()
    }
}

/// What a forecast asked for this tick, applied by [`apply_forecast`] where presets can be
/// loaded.
#[derive(Debug, Clone, PartialEq)]
pub enum ForecastAction {
    Preset { name: String, seconds: f32 },
}

/// A forecast being played.
#[derive(Debug, Clone, PartialEq)]
pub struct ForecastState {
    pub desc: ForecastDesc,
    /// The asset it came from, for the save and the tools.
    pub path: String,
    /// Game hours since the forecast's day 0 began (midnight).
    pub hours: f64,
    /// Written entries and storms fired, in this cycle.
    pub entries_done: usize,
    pub storms_done: usize,
    /// Cycles of `repeat_days` completed.
    pub cycle: u64,
    /// The last random slot drawn.
    pub slot: Option<u64>,
}

/// How far a forecast has got: what the server sends so that a client's copy of the same
/// forecast stands where the server's does (Phase 53b). The forecast itself, its entries and
/// its storms, comes from the client's own `*.forecast.ron`; only the progress is on the wire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForecastProgress {
    pub hours: f64,
    pub entries_done: usize,
    pub storms_done: usize,
    pub cycle: u64,
    pub slot: Option<u64>,
}

impl ForecastState {
    /// Where this forecast has got to.
    pub fn progress(&self) -> ForecastProgress {
        ForecastProgress {
            hours: self.hours,
            entries_done: self.entries_done,
            storms_done: self.storms_done,
            cycle: self.cycle,
            slot: self.slot,
        }
    }

    /// Stands this forecast where `progress` says, clamped to what it holds.
    pub fn set_progress(&mut self, progress: ForecastProgress) {
        if progress.hours.is_finite() {
            self.hours = progress.hours.max(0.0);
        }
        self.entries_done = progress.entries_done.min(self.desc.entries.len());
        self.storms_done = progress.storms_done.min(self.desc.storms.len());
        self.cycle = progress.cycle;
        self.slot = progress.slot;
    }
}

/// Domain constants for the map's seeded draws.
const DOMAIN_FORECAST: u64 = 0x4643_5354; // "FCST"

/// Seconds the air's humidity takes to follow what is falling.
const HUMIDITY_SECONDS: f32 = 600.0;

/// The weather over the world. A resource beside [`Weather`] wherever there is weather.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WeatherMap {
    pub volumes: Vec<PlacedVolume>,
    pub storms: Vec<StormCell>,
    pub climate: Option<ClimateDesc>,
    /// The air's humidity where there are no volumes or storms, under a climate.
    pub humidity: f32,
    pub forecast: Option<ForecastState>,
    /// Asked for by the forecast and not applied yet.
    pub actions: Vec<ForecastAction>,
    next_id: u64,
}

impl WeatherMap {
    /// A map with a climate (or none) and nothing else.
    pub fn new(climate: Option<ClimateDesc>) -> Self {
        Self {
            humidity: climate.map_or(0.0, |c| c.humidity),
            climate,
            next_id: 1,
            ..Default::default()
        }
    }

    /// Whether anything makes one place's weather differ from the global fields.
    pub fn varies(&self) -> bool {
        !self.volumes.is_empty() || !self.storms.is_empty() || self.climate.is_some()
    }

    /// Adds a storm centred at world `(x, z)`, returning its id.
    pub fn spawn_storm(&mut self, x: f32, z: f32, desc: StormCellDesc) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.storms.push(StormCell {
            id,
            desc,
            position: [x, z],
            age: 0.0,
        });
        id
    }

    /// Replaces the storms with a server's, keeping ids issued here from colliding with them.
    pub fn set_storms(&mut self, storms: Vec<StormCell>) {
        self.next_id = self
            .next_id
            .max(storms.iter().map(|s| s.id + 1).max().unwrap_or(1));
        self.storms = storms;
    }

    /// The weather at `point` with the global weather `weather` as the base, the clock's
    /// `time_of_day`, `date` and `latitude` deciding the climate's part.
    pub fn sample(&self, weather: &Weather, point: Vec3) -> WeatherSample {
        self.sampler(weather).at(point)
    }

    /// The weather that whoever carries `tags` feels at `point`: [`WeatherMap::sample`] with
    /// only the volumes their tags match (Phase 54a).
    pub fn sample_tagged(&self, weather: &Weather, point: Vec3, tags: &TagSet) -> WeatherSample {
        self.sampler(weather).at_tagged(point, tags)
    }

    /// [`WeatherMap::sample`] for many points at one moment: the base weather and the
    /// climate's clock and season are worked out once, so each point costs only its height,
    /// the volumes and the storms. What the surface grid samples each of its cells with.
    pub fn sampler<'a>(&'a self, weather: &Weather) -> FieldSampler<'a> {
        FieldSampler {
            map: self,
            base: weather.base_sample(),
            climate: self.climate.map(|climate| {
                (
                    climate,
                    climate_offset(&climate, weather, climate.sea_level),
                )
            }),
        }
    }

    fn sample_over(
        &self,
        base: WeatherSample,
        climate: Option<(ClimateDesc, f32)>,
        point: Vec3,
        tags: &TagSet,
    ) -> WeatherSample {
        let mut sample = base;
        if let Some((climate, at_sea_level)) = climate {
            sample.temperature +=
                at_sea_level - climate.lapse_rate * (point.y - climate.sea_level) / 1000.0;
            sample.humidity = self.humidity;
        }
        for volume in self.volumes.iter().filter(|v| v.applies_to(tags)) {
            let w = volume.weight(point);
            if w > 0.0 {
                apply_override(&mut sample, &volume.desc.weather, w);
            }
        }
        self.apply_storms(&mut sample, point.x, point.z);
        sample
    }

    fn apply_storms(&self, sample: &mut WeatherSample, x: f32, z: f32) {
        for storm in &self.storms {
            let k = storm.weight(x, z);
            if k <= 0.0 {
                continue;
            }
            let d = &storm.desc;
            sample.cloud_cover += (1.0 - sample.cloud_cover) * k;
            sample.cloud_type += (2.0 - sample.cloud_type) * k;
            sample.precipitation = sample.precipitation.max(d.precipitation * k);
            sample.lightning_rate = sample.lightning_rate.max(d.lightning_rate * k);
            sample.wind_speed += d.wind * k;
            sample.temperature -= d.chill * k;
            sample.humidity += (1.0 - sample.humidity) * k;
            sample.fog_density += 0.004 * k;
        }
    }

    /// The steady wind at `point` (no gust) over a base weather `base`: the volumes' and the
    /// storms' wind laid over it, as a vector.
    pub fn steady_wind(&self, base: &WeatherSample, point: Vec3) -> Vec3 {
        let mut sample = *base;
        let place = TagSet::new();
        for volume in self.volumes.iter().filter(|v| v.applies_to(&place)) {
            let w = volume.weight(point);
            if w > 0.0 {
                apply_override(&mut sample, &volume.desc.weather, w);
            }
        }
        self.apply_storms(&mut sample, point.x, point.z);
        sample.wind_vector()
    }

    /// The wind a storm at `(x, z)` drifts on: the field's without the storms themselves.
    fn steering_wind(&self, weather: &Weather, x: f32, z: f32) -> Vec3 {
        let point = Vec3::new(x, 0.0, z);
        let mut sample = weather.base_sample();
        let place = TagSet::new();
        for volume in self.volumes.iter().filter(|v| v.applies_to(&place)) {
            let w = volume.weight(point);
            if w > 0.0 {
                apply_override(&mut sample, &volume.desc.weather, w);
            }
        }
        sample.wind_vector()
    }

    /// Carries the storms `step` seconds on with the field's wind, ages them and lets the dead
    /// go: the movers' half of [`WeatherMap::advance`], and what a client walks a server's
    /// storms on by to cover the message's trip (Phase 53b).
    pub fn drift_storms(&mut self, weather: &Weather, step: f32) {
        let winds: Vec<Vec3> = self
            .storms
            .iter()
            .map(|s| self.steering_wind(weather, s.position[0], s.position[1]))
            .collect();
        for (storm, wind) in self.storms.iter_mut().zip(winds) {
            let v = wind * storm.desc.drift;
            storm.position[0] += v.x * step;
            storm.position[1] += v.z * step;
            storm.age += step;
        }
        self.storms.retain(StormCell::alive);
    }

    /// One fixed step: storms drift, age and die; the humidity follows the rain; the forecast
    /// moves on and queues what it asks for. `game_hours` is how far the clock moved.
    pub fn advance(&mut self, weather: &Weather, step: f32, game_hours: f64) {
        self.drift_storms(weather, step);
        if let Some(climate) = self.climate {
            let falling = weather.base_sample().precipitation;
            let temperature = weather.base_sample().temperature;
            let target = (climate.humidity + 0.4 * falling
                - 0.01 * (temperature - 15.0).max(0.0)
                - 0.005 * weather.wind_speed())
            .clamp(0.0, 1.0);
            self.humidity += (target - self.humidity) * (step / HUMIDITY_SECONDS).min(1.0);
        }
        self.advance_forecast(weather, game_hours);
    }

    fn advance_forecast(&mut self, weather: &Weather, game_hours: f64) {
        let Some(mut forecast) = self.forecast.take() else {
            return;
        };
        // A client's forecast keeps time with the server's but does nothing about it: the
        // presets it would take reach it in the weather message, and the storms it would spawn
        // are in the same message's storms (Phase 53b). Acting on them here as well would spawn
        // every forecast storm twice, once under the client's own id.
        let acts = weather.has_authority();
        forecast.hours += game_hours;
        if let Some(days) = forecast.desc.repeat_days.filter(|d| *d > 0) {
            let period = f64::from(days) * 24.0;
            let cycle = (forecast.hours / period).floor() as u64;
            if cycle > forecast.cycle {
                forecast.cycle = cycle;
                forecast.entries_done = 0;
                forecast.storms_done = 0;
            }
        }
        let offset = forecast
            .desc
            .repeat_days
            .map_or(0.0, |d| forecast.cycle as f64 * f64::from(d) * 24.0);
        let now = forecast.hours - offset;
        let at = |day: u32, hour: f32| f64::from(day) * 24.0 + f64::from(hour);
        while let Some(entry) = forecast.desc.entries.get(forecast.entries_done) {
            if at(entry.day, entry.hour) > now {
                break;
            }
            if acts {
                self.actions.push(ForecastAction::Preset {
                    name: entry.preset.clone(),
                    seconds: entry.transition.unwrap_or(-1.0),
                });
            }
            forecast.entries_done += 1;
        }
        while let Some(storm) = forecast.desc.storms.get(forecast.storms_done) {
            if at(storm.day, storm.hour) > now {
                break;
            }
            let (x, z, cell) = (storm.at[0], storm.at[1], storm.cell);
            forecast.storms_done += 1;
            if acts {
                self.spawn_storm(x, z, cell);
            }
        }
        if let Some(random) = forecast.desc.random.clone()
            && random.every_hours > 0.0
        {
            let slot = (forecast.hours / f64::from(random.every_hours)).floor() as u64;
            if forecast.slot != Some(slot) && acts {
                forecast.slot = Some(slot);
                let mut mix = crate::weather::Mix::new(&[weather.seed(), DOMAIN_FORECAST, slot]);
                let position = weather.season_position();
                let odds_of = |name: &str, odds: f32| {
                    let season = random
                        .season_odds
                        .iter()
                        .find(|(n, _)| n == name)
                        .map_or(1.0, |(_, by)| seasonal_scale(*by, position));
                    (odds * season).max(0.0)
                };
                let total: f32 = random.presets.iter().map(|(n, w)| odds_of(n, *w)).sum();
                let mut pick = mix.unit() * total;
                for (name, odds) in &random.presets {
                    pick -= odds_of(name, *odds);
                    if pick < 0.0 {
                        self.actions.push(ForecastAction::Preset {
                            name: name.clone(),
                            seconds: random.transition,
                        });
                        break;
                    }
                }
                if mix.unit() < random.storm_chance {
                    // Upwind of the origin, so it comes over.
                    let wind = weather.base_sample().wind_vector();
                    let upwind = if wind.length() > 1e-3 {
                        -wind.normalize()
                    } else {
                        Vec3::new(-1.0, 0.0, 0.0)
                    };
                    let spread = (mix.unit() - 0.5) * random.storm_distance;
                    let side = Vec3::new(-upwind.z, 0.0, upwind.x);
                    let at = upwind * random.storm_distance + side * spread;
                    self.spawn_storm(at.x, at.z, random.storm);
                }
            }
        }
        self.forecast = Some(forecast);
    }

    /// FNV-1a over the storms, the humidity and the forecast's progress: what the report
    /// carries beside the weather hash.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bits: u64| {
            for byte in bits.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for storm in &self.storms {
            eat(storm.id);
            for value in [storm.position[0], storm.position[1], storm.age] {
                eat(u64::from(value.to_bits()));
            }
        }
        eat(u64::from(self.humidity.to_bits()));
        if let Some(forecast) = &self.forecast {
            eat(forecast.hours.to_bits());
            eat(forecast.entries_done as u64);
            eat(forecast.storms_done as u64);
            eat(forecast.cycle);
        }
        hash
    }
}

/// What a forecast does at one moment of a preview (Phase 53h): a preset it takes, or a storm
/// it spawns, `hours` after the preview's start.
#[derive(Debug, Clone, PartialEq)]
pub enum ForecastStop {
    Preset {
        hours: f64,
        name: String,
    },
    Storm {
        hours: f64,
        id: u64,
        at: [f32; 2],
        radius: f32,
    },
}

impl ForecastStop {
    pub fn hours(&self) -> f64 {
        match self {
            Self::Preset { hours, .. } | Self::Storm { hours, .. } => *hours,
        }
    }
}

/// The map as a forecast would have it `hours` from now, worked out without running the world:
/// the preset it would be in (the last one it took, or `None` if it took none), its storms
/// drifted and aged, and every stop on the way. What the editor's forecast timeline draws and
/// scrubs (Phase 53h).
#[derive(Debug, Clone, PartialEq)]
pub struct ForecastPreview {
    pub hours: f64,
    pub preset: Option<String>,
    pub map: WeatherMap,
    pub stops: Vec<ForecastStop>,
}

/// Real seconds a preview steps by: coarse beside the fixed step, fine beside a storm's life.
const PREVIEW_STEP_SECONDS: f32 = 5.0;

/// Runs `map`'s forecast `hours` of game time ahead of where it stands on a copy, with the
/// weather `weather` as its base (the clock's day length turning hours into the seconds the
/// storms drift over; a stopped clock runs the forecast in real time). The copy's storms are
/// its own: nothing in the world moves.
pub fn preview_forecast(map: &WeatherMap, weather: &Weather, hours: f64) -> ForecastPreview {
    let mut copy = map.clone();
    copy.actions.clear();
    let seconds_per_hour = if weather.advance_time && weather.day_length > 0.0 {
        f64::from(weather.day_length) / 24.0
    } else {
        3600.0
    };
    let step_hours = f64::from(PREVIEW_STEP_SECONDS) / seconds_per_hour;
    let steps = (hours.max(0.0) / step_hours).ceil() as u64;
    let mut preset = None;
    let mut stops = Vec::new();
    let mut known: Vec<u64> = copy.storms.iter().map(|s| s.id).collect();
    for i in 0..steps {
        let this = (hours - i as f64 * step_hours).min(step_hours);
        let seconds = (this * seconds_per_hour) as f32;
        copy.advance(weather, seconds, this);
        let at = (i as f64 * step_hours + this).min(hours);
        for action in copy.actions.drain(..) {
            let ForecastAction::Preset { name, .. } = action;
            preset = Some(name.clone());
            stops.push(ForecastStop::Preset { hours: at, name });
        }
        for storm in &copy.storms {
            if !known.contains(&storm.id) {
                known.push(storm.id);
                stops.push(ForecastStop::Storm {
                    hours: at,
                    id: storm.id,
                    at: storm.position,
                    radius: storm.desc.radius,
                });
            }
        }
    }
    ForecastPreview {
        hours,
        preset,
        map: copy,
        stops,
    }
}

/// The field at one moment, for sampling many points: see [`WeatherMap::sampler`].
#[derive(Debug, Clone, Copy)]
pub struct FieldSampler<'a> {
    map: &'a WeatherMap,
    base: WeatherSample,
    /// The climate, and its part of the temperature at sea level now.
    climate: Option<(ClimateDesc, f32)>,
}

impl FieldSampler<'_> {
    /// The weather at `point`, exactly as [`WeatherMap::sample`] answers it.
    pub fn at(&self, point: Vec3) -> WeatherSample {
        self.map
            .sample_over(self.base, self.climate, point, &TagSet::new())
    }

    /// The weather whoever carries `tags` feels at `point` (Phase 54a).
    pub fn at_tagged(&self, point: Vec3, tags: &TagSet) -> WeatherSample {
        self.map.sample_over(self.base, self.climate, point, tags)
    }
}

/// The climate's part of the temperature at height `y`: the hour, the season and the height.
pub fn climate_offset(climate: &ClimateDesc, weather: &Weather, y: f32) -> f32 {
    use std::f32::consts::TAU;
    // Coldest before dawn (3 o'clock), warmest mid-afternoon (15 o'clock).
    let diurnal = -0.5 * climate.diurnal_range * (TAU * (weather.time_of_day - 3.0) / 24.0).cos();
    let seasonal = 0.5 * climate.season_range * season_warmth(weather.date, weather.latitude);
    let altitude = -climate.lapse_rate * (y - climate.sea_level) / 1000.0;
    diurnal + seasonal + altitude
}

/// How far into summer the date is at the latitude, −1 (midwinter) to 1 (midsummer): the
/// northern summer peaks in mid-July, the southern in mid-January, and the equator has none.
pub fn season_warmth(date: u32, latitude: f32) -> f32 {
    let phase = std::f32::consts::TAU * (date as f32 - 196.0) / 365.0;
    let strength = (latitude.abs() / 30.0).min(1.0);
    phase.cos() * strength * latitude.signum()
}

/// The season the date makes at the latitude, as an `ACKEE_SEASON_*` (0 spring, 1 summer,
/// 2 autumn, 3 winter) and how far through it, 0 to 1: the northern spring from the March
/// equinox (day 79), the southern seasons half a year round.
pub fn season(date: u32, latitude: f32) -> (u32, f32) {
    // Each season's first day in the north: spring, summer, autumn, winter.
    const STARTS: [u32; 4] = [79, 172, 266, 355];
    let date = date.clamp(1, 366);
    let (index, start, end) = if date >= STARTS[3] || date < STARTS[0] {
        let start = STARTS[3];
        let into = if date >= start {
            date - start
        } else {
            date + 366 - start
        };
        let length = STARTS[0] + 366 - start;
        (3u32, into, length)
    } else {
        let i = STARTS.iter().rposition(|s| date >= *s).unwrap_or(0);
        (i as u32, date - STARTS[i], STARTS[i + 1] - STARTS[i])
    };
    let index = if latitude < 0.0 {
        (index + 2) % 4
    } else {
        index
    };
    (index, start as f32 / end.max(1) as f32)
}

fn apply_override(sample: &mut WeatherSample, o: &WeatherOverrideDesc, w: f32) {
    let lerp = |a: f32, b: f32| a + (b - a) * w;
    if let Some(v) = o.cloud_cover {
        sample.cloud_cover = lerp(sample.cloud_cover, v);
    }
    if let Some(v) = o.cloud_type {
        sample.cloud_type = lerp(sample.cloud_type, v.index());
    }
    if let Some(v) = o.precipitation {
        sample.precipitation = lerp(sample.precipitation, v);
    }
    if let Some(kind) = o.kind
        && w >= 0.5
    {
        sample.kind = kind;
    }
    if let Some(v) = o.temperature {
        sample.temperature = lerp(sample.temperature, v);
    }
    if let Some(v) = o.humidity {
        sample.humidity = lerp(sample.humidity, v);
    }
    if let Some(v) = o.wind_direction {
        let turn = (v - sample.wind_direction + 180.0).rem_euclid(360.0) - 180.0;
        sample.wind_direction = (sample.wind_direction + turn * w).rem_euclid(360.0);
    }
    if let Some(v) = o.wind_speed {
        sample.wind_speed = lerp(sample.wind_speed, v);
    }
    if let Some(v) = o.fog_density {
        sample.fog_density = lerp(sample.fog_density, v);
    }
}

/// The weather at a world point: the map over the global weather; `None` without weather.
pub fn weather_at(world: &World, point: Vec3) -> Option<WeatherSample> {
    let weather = world.resource::<Weather>()?;
    Some(match world.resource::<WeatherMap>() {
        Some(map) => map.sample(weather, point),
        None => weather.base_sample(),
    })
}

/// The weather an entity feels where it stands (Phase 54a): the map over the global weather,
/// with the volumes its gameplay tags match (its own and those its effects grant). `None`
/// without weather, or for an entity that is not placed.
pub fn weather_for(world: &World, entity: Entity) -> Option<WeatherSample> {
    let weather = world.resource::<Weather>()?;
    let point = world_transform(world, entity)?.translation;
    Some(match world.resource::<WeatherMap>() {
        Some(map) => {
            let tags = ackee_scene::gameplay::tags_of(world, entity);
            map.sample_tagged(weather, point, &tags)
        }
        None => weather.base_sample(),
    })
}

/// Gathers the volumes where their entities stand, in a stable order (priority, then entity).
pub fn gather_volumes(world: &World) -> Vec<PlacedVolume> {
    let mut volumes: Vec<PlacedVolume> = world
        .query_ref::<(Entity, &WeatherVolume)>()
        .filter_map(|(entity, volume)| {
            let t = world_transform(world, entity)?;
            Some(PlacedVolume {
                desc: volume.0.clone(),
                center: t.translation,
                rotation: t.rotation,
                order: entity.to_bits(),
            })
        })
        .collect();
    volumes.sort_by_key(|v| (v.desc.priority, v.order));
    volumes
}

/// The map's fixed step, after the weather's: gathers the volumes, starts the storms scene
/// entities ask for, advances everything, moves the storm entities with their storms, and
/// samples the field at the camera into [`Weather::set_local`].
pub fn update_map(world: &mut World) {
    if world.resource::<Weather>().is_none() {
        return;
    }
    let Some(fixed) = world.resource::<ackee_core::FixedTime>() else {
        return;
    };
    let step = fixed.step_secs();
    if world.resource::<WeatherMap>().is_none() {
        world.insert_resource(WeatherMap::new(None));
    }
    let volumes = gather_volumes(world);
    // Storm entities that have not started their storm yet.
    let unstarted: Vec<(Entity, StormCellDesc, Vec3)> = world
        .query_ref::<(Entity, &StormCellMarker)>()
        .filter(|(_, m)| m.storm.is_none())
        .filter_map(|(e, m)| Some((e, m.desc, world_transform(world, e)?.translation)))
        .collect();
    let camera = world
        .query_ref::<(&Transform, &ackee_render::Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(t, _)| t.translation);
    let Some(mut map) = world.remove_resource::<WeatherMap>() else {
        return;
    };
    map.volumes = volumes;
    for (entity, desc, at) in unstarted {
        let id = map.spawn_storm(at.x, at.z, desc);
        if let Some(marker) = world.get_mut::<StormCellMarker>(entity) {
            marker.storm = Some(id);
        }
    }
    {
        let weather = world.resource::<Weather>().expect("checked above");
        let hours = if weather.advance_time && weather.day_length > 0.0 {
            24.0 * f64::from(step) / f64::from(weather.day_length)
        } else {
            0.0
        };
        map.advance(weather, step, hours);
    }
    // Storm entities follow their storms; one whose storm has died stays where it ended.
    let markers: Vec<(Entity, u64)> = world
        .query_ref::<(Entity, &StormCellMarker)>()
        .filter_map(|(e, m)| Some((e, m.storm?)))
        .collect();
    for (entity, id) in markers {
        if let (Some(storm), Some(t)) = (
            map.storms.iter().find(|s| s.id == id),
            world.get_mut::<Transform>(entity),
        ) {
            t.translation.x = storm.position[0];
            t.translation.z = storm.position[1];
        }
    }
    let local = {
        let weather = world.resource::<Weather>().expect("checked above");
        map.varies().then(|| map.sample(weather, camera))
    };
    let changed = local.is_some()
        || world
            .resource::<Weather>()
            .is_some_and(|w| w.local().is_some());
    if let Some(weather) = world.resource_mut::<Weather>() {
        weather.set_local(local);
    }
    world.insert_resource(map);
    // What blows and what sounds follow the weather here rather than the global fields.
    if changed && let Some(weather) = world.resource::<Weather>() {
        let wind = weather.wind_vector();
        let ambience = crate::weather::ambience_inputs(weather);
        crate::simulation::set_wind(world, wind);
        if let Some(current) = world.resource_mut::<crate::audio::Ambience>() {
            current.inputs = ambience;
        }
    }
}

/// Applies what the forecast asked for: presets by name, over their own transition or the
/// forecast's. A system after [`update_map`], where preset files can be read.
pub fn apply_forecast(world: &mut World) {
    let actions = match world.resource_mut::<WeatherMap>() {
        Some(map) => std::mem::take(&mut map.actions),
        None => return,
    };
    for action in actions {
        match action {
            ForecastAction::Preset { name, seconds } => {
                let result = if seconds < 0.0 {
                    crate::weather::apply_preset_named_own(world, &name)
                } else {
                    crate::weather::apply_preset_named(world, &name, seconds)
                };
                if let Err(message) = result {
                    ackee_core::log::warn!(%message, "a forecast's preset did not apply");
                }
            }
        }
    }
}

/// The base rates of the emitters the seasons scale, kept from the first time they were seen.
#[derive(Debug, Clone, Default)]
struct SeasonalRates(std::collections::BTreeMap<u64, f32>);

/// Turns the year (Phase 53e): sets every seasonal tint's material parameter to its colour at
/// this point of the year, and scales the seasonal emitters' rates. A system after the
/// weather, once a frame; without a `seasons` section nothing is touched.
pub fn update_seasons(world: &mut World) {
    let Some((position, seasons)) = world
        .resource::<Weather>()
        .and_then(|w| Some((w.season_position(), w.seasons()?.clone())))
    else {
        return;
    };
    if let Some(renderer) = world.resource_mut::<ackee_render::Renderer>() {
        for tint in &seasons.tints {
            let [r, g, b] = tint.at(position);
            renderer.set_material_parameter(&tint.parameter, [r, g, b, 1.0]);
        }
    }
    if seasons.particles.is_empty() {
        return;
    }
    let mut rates = world.remove_resource::<SeasonalRates>().unwrap_or_default();
    let named: Vec<(Entity, [f32; 4])> = world
        .query_ref::<(Entity, &ackee_scene::Name)>()
        .filter_map(|(e, name)| {
            seasons
                .particles
                .iter()
                .find(|(n, _)| *n == name.0)
                .map(|(_, rates)| (e, *rates))
        })
        .collect();
    for (entity, by_season) in named {
        let scale = seasonal_scale(by_season, position);
        if let Some(emitter) = world.get_mut::<ackee_render::ParticleEmitter>(entity) {
            let base = *rates.0.entry(entity.to_bits()).or_insert(emitter.desc.rate);
            emitter.desc.rate = base * scale;
        }
    }
    world.insert_resource(rates);
}

/// How strong the sky's events are this frame (Phase 53g), into the
/// [`ackee_render::sky_events::SkyEvents`] resource the renderer reads; removed where the scene
/// asks for none. A system after the sun and moon are placed, once a frame.
pub fn feed_sky_events(world: &mut World) {
    let Some(weather) = world.resource::<Weather>() else {
        world.remove_resource::<ackee_render::sky_events::SkyEvents>();
        return;
    };
    let Some(sky) = weather.sky_events().cloned() else {
        world.remove_resource::<ackee_render::sky_events::SkyEvents>();
        return;
    };
    let sun = weather.sun_direction();
    let elevation = sun.y.clamp(-1.0, 1.0).asin().to_degrees();
    let (wet, _) = weather.falling_kind().wet_and_settle();
    let rain = weather.precipitation_intensity() * wet;
    let cover = weather.cloud_cover();
    // Warmer and dimmer as the sun nears the horizon.
    let low = (1.0 - (elevation / 30.0).clamp(0.0, 1.0)).powi(2);
    let sun_color = [1.0, 0.95 - 0.25 * low, 0.88 - 0.45 * low];
    let camera = world
        .query_ref::<(&Transform, &ackee_render::Camera)>()
        .find(|(_, camera)| camera.active)
        .map(|(t, _)| *t);
    // Drops land on a lens out in the open, the more the more it faces up into the rain.
    let open = camera.map_or(1.0, |t| {
        world
            .resource::<crate::surface::SurfaceGrid>()
            .map_or(1.0, |grid| grid.sky_at(t.translation.x, t.translation.z))
    });
    let facing = camera.map_or(0.5, |t| {
        let forward = t.rotation * Vec3::NEG_Z;
        (0.5 + 0.5 * forward.y).clamp(0.0, 1.0)
    });
    let events = ackee_render::sky_events::SkyEvents {
        rainbow: if sky.rainbows {
            ackee_render::sky_events::rainbow_strength(rain, elevation, cover)
        } else {
            0.0
        },
        cirrus: sky.cirrus * (1.0 - cover).clamp(0.0, 1.0) * f32::from(u8::from(elevation > -6.0)),
        horizon_band: sky.horizon_band * cover,
        lens_drops: if sky.lens_drops && lens_drops_enabled(world) {
            (rain * open * (0.4 + 0.6 * facing)).clamp(0.0, 1.0)
        } else {
            0.0
        },
        sun_direction: sun,
        sun_color,
        seconds: weather.tick() as f32 * ackee_render::precipitation::TICK_SECONDS as f32,
        wind: weather.wind_vector(),
    };
    world.insert_resource(events);
}

/// Whether the game lets drops land on the lens (Phase 53g): a camera effect a game can switch
/// off at run time, from an options menu or for a cutscene, whatever the scene's `sky_events`
/// ask for. A world resource; without one the drops are on. It is a choice of how the frame is
/// drawn, so it is in no weather hash, save or replication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LensDrops {
    pub enabled: bool,
}

impl Default for LensDrops {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Switches the lens drops on or off from the next frame (see [`LensDrops`]).
pub fn set_lens_drops(world: &mut World, enabled: bool) {
    world.insert_resource(LensDrops { enabled });
}

/// Whether the lens drops are on: the game's switch, on unless it turned them off.
pub fn lens_drops_enabled(world: &World) -> bool {
    world
        .resource::<LensDrops>()
        .is_none_or(|drops| drops.enabled)
}

/// A per-season number at a point of the year, blended as the tints are.
pub fn seasonal_scale(by_season: [f32; 4], position: f32) -> f32 {
    let t = position.rem_euclid(4.0);
    let i = t.floor() as usize % 4;
    let f = t - t.floor();
    let f = f * f * (3.0 - 2.0 * f);
    by_season[i] + (by_season[(i + 1) % 4] - by_season[i]) * f
}

/// Starts a forecast from `*.forecast.ron` at `path` (under the asset root). At load the clock
/// puts it at its own time of day; the latest entry already due is taken at once.
pub fn start_forecast(world: &mut World, asset_root: &Path, path: &str) -> Result<(), String> {
    let desc = ForecastDesc::load(&asset_root.join(path)).map_err(|e| e.to_string())?;
    let hours = world
        .resource::<Weather>()
        .map_or(0.0, |w| f64::from(w.time_of_day));
    let mut map = world
        .remove_resource::<WeatherMap>()
        .unwrap_or_else(|| WeatherMap::new(None));
    // Entries before now: only the last is taken (snapped), the rest are history.
    let due = desc
        .entries
        .iter()
        .take_while(|e| f64::from(e.day) * 24.0 + f64::from(e.hour) <= hours)
        .count();
    let snap = due.checked_sub(1).map(|i| desc.entries[i].preset.clone());
    let storms_due = desc
        .storms
        .iter()
        .take_while(|s| f64::from(s.day) * 24.0 + f64::from(s.hour) <= hours)
        .count();
    map.forecast = Some(ForecastState {
        desc,
        path: path.to_owned(),
        hours,
        entries_done: due,
        storms_done: storms_due,
        cycle: 0,
        slot: None,
    });
    world.insert_resource(map);
    if let Some(name) = snap {
        crate::weather::apply_preset_named(world, &name, 0.0)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::format::WeatherDesc;

    fn weather() -> Weather {
        Weather::from_desc(
            &WeatherDesc {
                temperature: 10.0,
                ..Default::default()
            },
            3,
        )
    }

    #[test]
    fn an_empty_map_is_the_global_weather() {
        let weather = weather();
        let map = WeatherMap::new(None);
        assert!(!map.varies());
        assert_eq!(
            map.sample(&weather, Vec3::new(500.0, 30.0, -200.0)),
            weather.base_sample()
        );
    }

    #[test]
    fn a_volume_overrides_inside_and_fades_over_its_falloff() {
        let weather = weather();
        let mut map = WeatherMap::new(None);
        map.volumes.push(PlacedVolume {
            desc: WeatherVolumeDesc {
                shape: WeatherVolumeShapeDesc::Sphere { radius: 100.0 },
                falloff: 50.0,
                weather: WeatherOverrideDesc {
                    temperature: Some(-5.0),
                    precipitation: Some(0.8),
                    kind: Some(PrecipitationKind::Auto),
                    ..Default::default()
                },
                ..Default::default()
            },
            center: Vec3::ZERO,
            rotation: Default::default(),
            order: 0,
        });
        let inside = map.sample(&weather, Vec3::new(50.0, 0.0, 0.0));
        assert_eq!(inside.temperature, -5.0);
        assert_eq!(inside.falling(), PrecipitationKind::Snow);
        let edge = map.sample(&weather, Vec3::new(125.0, 0.0, 0.0));
        assert!(edge.temperature > -5.0 && edge.temperature < 10.0);
        let outside = map.sample(&weather, Vec3::new(200.0, 0.0, 0.0));
        assert_eq!(outside.temperature, 10.0);
    }

    /// Phase 54a: a volume with `affects` is felt only by those whose tags match it; a place
    /// has no tags, so one that asks for a tag leaves places alone and one that only excludes
    /// is felt there as any volume is.
    #[test]
    fn a_volume_is_felt_only_by_the_tags_it_affects() {
        use ackee_scene::gameplay::rules::tags::TagQuery;
        let weather = weather();
        let volume = |affects: &str, temperature: f32, order: u64| PlacedVolume {
            desc: WeatherVolumeDesc {
                shape: WeatherVolumeShapeDesc::Sphere { radius: 100.0 },
                falloff: 0.0,
                weather: WeatherOverrideDesc {
                    temperature: Some(temperature),
                    ..Default::default()
                },
                affects: TagQuery::parse(affects),
                ..Default::default()
            },
            center: Vec3::ZERO,
            rotation: Default::default(),
            order,
        };
        let mut map = WeatherMap::new(None);
        // A chill only the undead feel, and a heat everyone but the sheltered feel, laid over
        // it.
        map.volumes.push(volume("Faction.Undead", -20.0, 0));
        map.volumes.push(volume("!Status.Sheltered", 30.0, 1));
        let at = Vec3::new(10.0, 0.0, 0.0);
        let felt = |tags: &[&str]| {
            map.sample_tagged(&weather, at, &TagSet::of(tags.iter().copied()))
                .temperature
        };
        assert_eq!(
            map.sample(&weather, at).temperature,
            30.0,
            "a place: the heat only"
        );
        assert_eq!(felt(&[]), 30.0);
        assert_eq!(felt(&["Faction.Human"]), 30.0);
        assert_eq!(
            felt(&["Status.Sheltered"]),
            10.0,
            "neither: the global weather"
        );
        assert_eq!(felt(&["Faction.Undead.Ghoul", "Status.Sheltered"]), -20.0);
        assert_eq!(
            felt(&["Faction.Undead"]),
            30.0,
            "both, the heat laid over the chill"
        );
        // The wind and a storm's steering read places too.
        assert_eq!(
            map.sample(&weather, Vec3::new(500.0, 0.0, 0.0)).temperature,
            10.0
        );

        // And in a world, for an entity where it stands, with its own tags.
        let mut world = World::new();
        world.insert_resource(weather.clone());
        world.insert_resource(map.clone());
        let ghoul = world.spawn_bundle((
            Transform::from_xyz(10.0, 0.0, 0.0),
            ackee_scene::gameplay::GameplayTags(TagSet::of(["Faction.Undead", "Status.Sheltered"])),
        ));
        let farmer = world.spawn_bundle((Transform::from_xyz(10.0, 0.0, 0.0),));
        let far = world.spawn_bundle((
            Transform::from_xyz(400.0, 0.0, 0.0),
            ackee_scene::gameplay::GameplayTags(TagSet::of(["Faction.Undead"])),
        ));
        assert_eq!(weather_for(&world, ghoul).unwrap().temperature, -20.0);
        assert_eq!(weather_for(&world, farmer).unwrap().temperature, 30.0);
        assert_eq!(weather_for(&world, far).unwrap().temperature, 10.0);
        assert_eq!(
            weather_at(&world, Vec3::new(10.0, 0.0, 0.0))
                .unwrap()
                .temperature,
            30.0
        );
        // A tag gameplay gives it is felt on the next question.
        ackee_scene::gameplay::remove_tag(&mut world, ghoul, "Status.Sheltered");
        assert_eq!(weather_for(&world, ghoul).unwrap().temperature, 30.0);
    }

    #[test]
    fn a_volume_reads_and_writes_its_filter_as_text() {
        let desc: WeatherVolumeDesc = ron::from_str(
            r#"(shape: Sphere(radius: 5.0), affects: "Faction.Undead, !Status.Sheltered")"#,
        )
        .unwrap();
        assert_eq!(desc.affects.all, ["Faction.Undead"]);
        assert_eq!(desc.affects.none, ["Status.Sheltered"]);
        let text = ron::to_string(&desc).unwrap();
        assert!(
            text.contains(r#"affects:"Faction.Undead, !Status.Sheltered""#),
            "{text}"
        );
        assert_eq!(ron::from_str::<WeatherVolumeDesc>(&text).unwrap(), desc);
        // Without one nothing is written, as before.
        let plain = ron::to_string(&WeatherVolumeDesc::default()).unwrap();
        assert!(!plain.contains("affects"), "{plain}");
    }

    #[test]
    fn a_storm_drifts_with_the_wind_and_dies() {
        let mut weather = weather();
        weather.snap(crate::weather::WeatherField::WindDirection, 90.0);
        weather.snap(crate::weather::WeatherField::WindSpeed, 10.0);
        let mut map = WeatherMap::new(None);
        map.spawn_storm(
            0.0,
            0.0,
            StormCellDesc {
                grow: 1.0,
                hold: 8.0,
                decay: 1.0,
                ..Default::default()
            },
        );
        for _ in 0..300 {
            map.advance(&weather, 1.0 / 60.0, 0.0);
        }
        // Five seconds east at 10 m/s.
        let storm = map.storms[0];
        assert!(
            (storm.position[0] - 50.0).abs() < 0.1,
            "{:?}",
            storm.position
        );
        let under = map.sample(&weather, Vec3::new(50.0, 0.0, 0.0));
        assert!(under.precipitation > 0.85 && under.lightning_rate > 3.0);
        for _ in 0..400 {
            map.advance(&weather, 1.0 / 60.0, 0.0);
        }
        assert!(map.storms.is_empty());
    }

    #[test]
    fn cooling_through_freezing_turns_rain_to_sleet_to_snow() {
        let kinds: Vec<PrecipitationKind> = [5.0, 1.0, -1.0]
            .into_iter()
            .map(|t| PrecipitationKind::Auto.at_temperature(t))
            .collect();
        assert_eq!(
            kinds,
            [
                PrecipitationKind::Rain,
                PrecipitationKind::Sleet,
                PrecipitationKind::Snow
            ]
        );
    }

    /// A weather at a seed, a date and a latitude, with a climate and seasons when given.
    fn dated(
        seed: u32,
        date: u32,
        climate: Option<ClimateDesc>,
        seasons: Option<ackee_scene::weather_map::SeasonsDesc>,
    ) -> Weather {
        Weather::from_desc(
            &WeatherDesc {
                temperature: 2.0,
                latitude: 45.0,
                date,
                climate,
                seasons,
                ..Default::default()
            },
            seed,
        )
    }

    /// A map playing a random forecast that draws a preset (and maybe a storm) every six hours.
    fn forecast_map(odds: &str) -> WeatherMap {
        let desc = ForecastDesc::parse(&format!(
            r#"(random: Some((
                every_hours: 6.0,
                presets: [("clear", 1.0), ("drizzle", 1.0), ("storm", 1.0)],
                storm_chance: 0.5,
                season_odds: [{odds}],
            )))"#
        ))
        .unwrap();
        let mut map = WeatherMap::new(None);
        map.forecast = Some(ForecastState {
            desc,
            path: "test.forecast.ron".into(),
            hours: 0.0,
            entries_done: 0,
            storms_done: 0,
            cycle: 0,
            slot: None,
        });
        map
    }

    /// Twenty draws: the presets asked for, and where each storm was born.
    fn draws(map: &mut WeatherMap, weather: &Weather) -> (Vec<ForecastAction>, Vec<[f32; 2]>) {
        let mut born = Vec::new();
        for _ in 0..20 {
            map.advance(weather, 0.0, 6.0);
            born.extend(map.storms.iter().map(|s| s.position));
            map.storms.clear();
        }
        (std::mem::take(&mut map.actions), born)
    }

    /// Phase 53b: a random forecast's draws are seeded by the scene's seed and the slot, so the
    /// same seed draws the same presets and storms every run, and another seed others.
    #[test]
    fn a_seeded_forecast_draws_the_same_weather_every_run() {
        let weather = dated(7, 80, None, None);
        let first = draws(&mut forecast_map(""), &weather);
        let again = draws(&mut forecast_map(""), &weather);
        assert_eq!(first, again);
        assert_eq!(first.0.len(), 20, "one preset a slot");
        assert!(
            !first.1.is_empty() && first.1.len() < 20,
            "{}",
            first.1.len()
        );
        let names: std::collections::BTreeSet<String> = first
            .0
            .iter()
            .map(|ForecastAction::Preset { name, .. }| name.clone())
            .collect();
        assert_eq!(names.len(), 3, "every preset is drawn: {names:?}");
        let other = draws(&mut forecast_map(""), &dated(8, 80, None, None));
        assert_ne!(first, other, "another seed, another forecast");
    }

    /// Phase 53e: a forecast's seasonal odds follow the date, unless the season is pinned, when
    /// the forecast is the same whatever the date.
    #[test]
    fn a_pinned_season_keeps_the_forecast_whatever_the_date() {
        // Storms only in winter.
        let odds = r#"("storm", (0.0, 0.0, 0.0, 10.0))"#;
        let storms = |actions: &[ForecastAction]| {
            actions
                .iter()
                .filter(|ForecastAction::Preset { name, .. }| name == "storm")
                .count()
        };
        let seasons = |pinned| ackee_scene::weather_map::SeasonsDesc {
            pinned,
            ..Default::default()
        };
        let july = draws(
            &mut forecast_map(odds),
            &dated(7, 196, None, Some(seasons(None))),
        );
        let january = draws(
            &mut forecast_map(odds),
            &dated(7, 15, None, Some(seasons(None))),
        );
        assert_eq!(storms(&july.0), 0, "no storms drawn in summer");
        assert!(storms(&january.0) > 5, "and mostly storms in winter");
        let pinned_july = draws(
            &mut forecast_map(odds),
            &dated(7, 196, None, Some(seasons(Some(1.0)))),
        );
        let pinned_january = draws(
            &mut forecast_map(odds),
            &dated(7, 15, None, Some(seasons(Some(1.0)))),
        );
        assert_eq!(pinned_july, pinned_january);
        assert_eq!(pinned_july, july, "pinned to summer is summer's forecast");
    }

    /// Phase 53e: the same place in July and January differs only in its temperature, which
    /// moves the snow line, and in the seasonal tints; the clouds, rain, wind and fog are the
    /// same.
    #[test]
    fn july_and_january_differ_only_by_the_tints_and_the_snow_line() {
        let climate = ClimateDesc {
            season_range: 16.0,
            diurnal_range: 0.0,
            ..Default::default()
        };
        let tint = ackee_scene::weather_map::SeasonalTintDesc {
            parameter: "leaves".into(),
            spring: [0.4, 0.8, 0.3],
            summer: [0.2, 0.6, 0.1],
            autumn: [0.8, 0.4, 0.1],
            winter: [0.5, 0.4, 0.3],
        };
        let seasons = ackee_scene::weather_map::SeasonsDesc {
            tints: vec![tint.clone()],
            ..Default::default()
        };
        let mut july = dated(3, 196, Some(climate), Some(seasons.clone()));
        let mut january = dated(3, 15, Some(climate), Some(seasons));
        for weather in [&mut july, &mut january] {
            weather.snap(crate::weather::WeatherField::PrecipitationIntensity, 0.6);
            weather.precipitation_kind = PrecipitationKind::Auto;
        }
        let map = WeatherMap::new(Some(climate));
        let (mut snow_line_july, mut snow_line_january) = (None, None);
        for metres in (0..4000).step_by(10) {
            let point = Vec3::new(120.0, metres as f32, -40.0);
            let (a, b) = (map.sample(&july, point), map.sample(&january, point));
            assert!(a.temperature > b.temperature + 15.0, "{a:?} {b:?}");
            let same = WeatherSample {
                temperature: b.temperature,
                ..a
            };
            assert_eq!(same, b, "only the temperature differs at {metres} m");
            if snow_line_july.is_none() && a.falling() == PrecipitationKind::Snow {
                snow_line_july = Some(metres);
            }
            if snow_line_january.is_none() && b.falling() == PrecipitationKind::Snow {
                snow_line_january = Some(metres);
            }
        }
        let (july_line, january_line) = (snow_line_july.unwrap(), snow_line_january.unwrap());
        assert!(
            july_line > january_line + 1000,
            "the snow line is lower in winter: {january_line} m and {july_line} m"
        );
        assert_ne!(
            tint.at(july.season_position()),
            tint.at(january.season_position())
        );
    }

    /// Phase 53c: a sandstorm (dust, in a volume of thick fog) is seen through as far as its
    /// fog density says, and a clear day beside it as far as the clear day's.
    #[test]
    fn a_sandstorms_visibility_is_its_fog_density() {
        let mut weather = weather();
        weather.snap(crate::weather::WeatherField::FogDensity, 0.002);
        let mut map = WeatherMap::new(None);
        map.volumes.push(PlacedVolume {
            desc: WeatherVolumeDesc {
                shape: WeatherVolumeShapeDesc::Sphere { radius: 500.0 },
                falloff: 0.0,
                weather: WeatherOverrideDesc {
                    precipitation: Some(0.7),
                    kind: Some(PrecipitationKind::Dust),
                    fog_density: Some(0.06),
                    wind_speed: Some(16.0),
                    ..Default::default()
                },
                ..Default::default()
            },
            center: Vec3::ZERO,
            rotation: Default::default(),
            order: 0,
        });
        let inside = map.sample(&weather, Vec3::new(100.0, 2.0, 0.0));
        assert_eq!(inside.falling(), PrecipitationKind::Dust);
        assert_eq!(
            inside.visibility(),
            ackee_scene::format::visibility(inside.fog_density)
        );
        assert!((inside.visibility() - 65.2).abs() < 0.01);
        let outside = map.sample(&weather, Vec3::new(900.0, 2.0, 0.0));
        assert_eq!(outside.visibility(), 3.912 / 0.002);
        // Dust neither wets nor settles.
        assert_eq!(inside.falling().wet_and_settle(), (0.0, 0.0));
    }

    /// Phase 53c: through an evening under a climate the air cools, and what falls goes from
    /// rain to sleet to snow, in that order and never back.
    #[test]
    fn rain_turns_to_sleet_then_snow_over_a_cooling_evening() {
        let climate = ClimateDesc {
            diurnal_range: 12.0,
            ..Default::default()
        };
        let mut weather = Weather::from_desc(
            &WeatherDesc {
                temperature: 2.5,
                time_of_day: 15.0,
                day_length: 24.0,
                advance_time: true,
                climate: Some(climate),
                ..Default::default()
            },
            5,
        );
        weather.snap(crate::weather::WeatherField::PrecipitationIntensity, 0.6);
        weather.precipitation_kind = PrecipitationKind::Auto;
        let map = WeatherMap::new(Some(climate));
        let mut kinds: Vec<PrecipitationKind> = Vec::new();
        let mut last = f32::INFINITY;
        // Twelve game hours, 15:00 to 03:00, at a day of twenty-four seconds.
        for tick in 0..720 {
            weather.advance(1.0 / 60.0, tick, Vec3::ZERO);
            let here = map.sample(&weather, Vec3::new(0.0, 0.0, 0.0));
            assert!(here.temperature <= last + 1e-4, "it only cools");
            last = here.temperature;
            if kinds.last() != Some(&here.falling()) {
                kinds.push(here.falling());
            }
        }
        assert_eq!(
            kinds,
            [
                PrecipitationKind::Rain,
                PrecipitationKind::Sleet,
                PrecipitationKind::Snow
            ]
        );
    }

    #[test]
    fn the_climate_cools_with_height_and_night() {
        let mut weather = weather();
        let climate = ClimateDesc::default();
        weather.set_time_of_day(15.0);
        let afternoon = climate_offset(&climate, &weather, 0.0);
        weather.set_time_of_day(3.0);
        let night = climate_offset(&climate, &weather, 0.0);
        assert!((afternoon - night - climate.diurnal_range).abs() < 1e-4);
        let summit = climate_offset(&climate, &weather, 2000.0);
        assert!((night - summit - 13.0).abs() < 1e-3);
        assert!(season_warmth(196, 50.0) > 0.99 && season_warmth(15, 50.0) < -0.95);
        assert!(season_warmth(15, -50.0) > 0.95);
        assert_eq!(season(80, 50.0).0, 0);
        assert_eq!(season(200, 50.0).0, 1);
        assert_eq!(season(300, 50.0).0, 2);
        assert_eq!(season(10, 50.0).0, 3);
        assert_eq!(season(360, 50.0).0, 3);
        assert_eq!(season(200, -30.0).0, 3);
    }
}
