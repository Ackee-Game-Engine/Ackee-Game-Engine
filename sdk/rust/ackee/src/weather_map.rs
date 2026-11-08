//! The weather over the world (ABI 1.36, Phase 53): the weather at any point (the global
//! weather with the volumes, the storms and the climate there), storm cells, forecasts and the
//! season.
//!
//! Everything is on the fixed step and the same on every machine. On an engine older than 1.36
//! every call answers `None`, nothing or `false`.
//!
//! ABI 1.51 adds deep snow and mud at a point ([`Context::deep_snow_resistance`],
//! [`Context::deep_snow_at`], [`Context::mud_at`], Phase 53f) and the weather an entity feels
//! through the volumes its tags match ([`Context::weather_for`], Phase 54a).

use ackee_script_api::*;

use crate::{Context, Vec3};

/// What is falling (ABI 1.36), beside 1.15's rain-or-snow [`crate::Precipitation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrecipitationKind {
    Rain,
    Snow,
    /// Half-melted snow.
    Sleet,
    /// Ice from a storm tower.
    Hail,
    /// Dust or sand on the wind.
    Dust,
    /// Volcanic ash.
    Ash,
}

impl PrecipitationKind {
    fn from_abi(kind: u32) -> Self {
        match kind {
            ACKEE_PRECIPITATION_SNOW => Self::Snow,
            ACKEE_PRECIPITATION_SLEET => Self::Sleet,
            ACKEE_PRECIPITATION_HAIL => Self::Hail,
            ACKEE_PRECIPITATION_DUST => Self::Dust,
            ACKEE_PRECIPITATION_ASH => Self::Ash,
            _ => Self::Rain,
        }
    }
}

/// The weather at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherSample {
    pub cloud_cover: f32,
    /// 0 stratus, 1 cumulus, 2 cumulonimbus, blended between.
    pub cloud_type: f32,
    /// How hard it falls, 0 to 1.
    pub precipitation: f32,
    /// What falls.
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
    /// How far one can see, metres (infinite in clear air).
    pub visibility: f32,
}

impl WeatherSample {
    fn from_abi(out: &AckeeWeatherSample) -> Self {
        Self {
            cloud_cover: out.cloud_cover,
            cloud_type: out.cloud_type,
            precipitation: out.precipitation,
            kind: PrecipitationKind::from_abi(out.kind),
            temperature: out.temperature,
            humidity: out.humidity,
            wind_direction: out.wind_direction,
            wind_speed: out.wind_speed,
            fog_density: out.fog_density,
            lightning_rate: out.lightning_rate,
            visibility: out.visibility,
        }
    }
}

/// A point as the ABI carries it.
fn abi_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

/// How a storm cell is made: see the book's Weather v2 page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StormCell {
    /// Metres from its centre to its edge.
    pub radius: f32,
    /// Rain at its centre at its height, 0 to 1.
    pub precipitation: f32,
    /// Strikes a minute at its centre at its height.
    pub lightning_rate: f32,
    /// Metres a second it adds to the wind at its centre.
    pub wind: f32,
    /// Seconds it takes to build, holds, and takes to die away.
    pub grow: f32,
    pub hold: f32,
    pub decay: f32,
    /// How fast it drifts, as a share of the wind where it is.
    pub drift: f32,
    /// Degrees its downdraught takes off the temperature at its centre.
    pub chill: f32,
}

impl Default for StormCell {
    fn default() -> Self {
        Self {
            radius: 600.0,
            precipitation: 0.9,
            lightning_rate: 4.0,
            wind: 8.0,
            grow: 60.0,
            hold: 240.0,
            decay: 120.0,
            drift: 1.0,
            chill: 4.0,
        }
    }
}

/// A storm in the sky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Storm {
    pub id: u64,
    /// World X and Z of its centre (Y is 0).
    pub position: Vec3,
    /// Seconds since it was born.
    pub age: f32,
    /// How built it is, 0 to 1.
    pub strength: f32,
}

/// A season.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Season {
    Spring,
    Summer,
    Autumn,
    Winter,
}

/// The season and how far into it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeasonInfo {
    pub season: Season,
    /// How far through it, 0 to 1.
    pub progress: f32,
    /// −1 midwinter to 1 midsummer.
    pub warmth: f32,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.36 calls.
    pub fn has_weather_map(&self) -> bool {
        self.api().abi_minor >= ACKEE_WEATHER_MAP_MINOR
    }

    /// The weather at a world point: the global weather with the volumes, the storms and the
    /// climate there. `None` without weather.
    pub fn weather_at(&self, at: Vec3) -> Option<WeatherSample> {
        if !self.has_weather_map() {
            return None;
        }
        let mut out = AckeeWeatherSample::default();
        // SAFETY: `out` is writable.
        let found = unsafe {
            (self.api().weather_at)(
                self.raw.host,
                AckeeVec3 {
                    x: at.x,
                    y: at.y,
                    z: at.z,
                },
                &mut out,
            )
        };
        found.then(|| WeatherSample::from_abi(&out))
    }

    /// Whether the host has the ABI 1.51 surface calls and [`Context::weather_for`].
    pub fn has_weather_surfaces(&self) -> bool {
        self.api().abi_minor >= ACKEE_WEATHER_SURFACES_MINOR
    }

    /// How hard the deep snow at a world point holds back something wading through it, 0 to 1
    /// (Phase 53f): what a game scales a character's or a vehicle's speed by, since the engine
    /// slows nothing on its own. 0 without deep snow, and on an older host.
    pub fn deep_snow_resistance(&self, at: Vec3) -> f32 {
        if !self.has_weather_surfaces() {
            return 0.0;
        }
        host_call!(self, weather_deep_snow_resistance, abi_vec3(at))
    }

    /// The deep snow's surface above the ground at a world point, metres: the plain snow cover
    /// where there is no deep snow. 0 without the surface simulation, and on an older host.
    pub fn deep_snow_at(&self, at: Vec3) -> f32 {
        if !self.has_weather_surfaces() {
            return 0.0;
        }
        host_call!(self, weather_deep_snow_depth, abi_vec3(at))
    }

    /// The mud's rut at a world point, 0 (none) to 1. 0 without mud, and on an older host.
    pub fn mud_at(&self, at: Vec3) -> f32 {
        if !self.has_weather_surfaces() {
            return 0.0;
        }
        host_call!(self, weather_mud, abi_vec3(at))
    }

    /// The weather an entity feels where it stands (Phase 54a): [`Context::weather_at`] its
    /// place, through the volumes its gameplay tags match. `None` without weather, for an
    /// entity that is not placed, and on an older host.
    pub fn weather_for(&self, entity: crate::Entity) -> Option<WeatherSample> {
        if !self.has_weather_surfaces() {
            return None;
        }
        let mut out = AckeeWeatherSample::default();
        host_call!(self, weather_for, entity.0, &mut out).then(|| WeatherSample::from_abi(&out))
    }

    /// Starts a storm cell centred over `at` (its Y is ignored). Its id; `None` without weather
    /// or on a machine without authority.
    pub fn spawn_storm(&mut self, at: Vec3, cell: StormCell) -> Option<u64> {
        if !self.has_weather_map() {
            return None;
        }
        let cell = AckeeStormCell {
            radius: cell.radius,
            precipitation: cell.precipitation,
            lightning_rate: cell.lightning_rate,
            wind: cell.wind,
            grow: cell.grow,
            hold: cell.hold,
            decay: cell.decay,
            drift: cell.drift,
            chill: cell.chill,
        };
        // SAFETY: `cell` is readable.
        let id = unsafe { (self.api().weather_storm_spawn)(self.raw.host, at.x, at.z, &cell) };
        (id != 0).then_some(id)
    }

    /// The storms in the sky, oldest first.
    pub fn storms(&self) -> Vec<Storm> {
        if !self.has_weather_map() {
            return Vec::new();
        }
        // SAFETY: a null output with no room only counts.
        let count = unsafe { (self.api().weather_storms)(self.raw.host, std::ptr::null_mut(), 0) };
        let mut out = vec![AckeeStorm::default(); count as usize];
        // SAFETY: `out` has room for `count`.
        let written =
            unsafe { (self.api().weather_storms)(self.raw.host, out.as_mut_ptr(), count) };
        out.truncate(written.min(count) as usize);
        out.into_iter()
            .map(|s| Storm {
                id: s.id,
                position: Vec3::new(s.x, 0.0, s.z),
                age: s.age,
                strength: s.strength,
            })
            .collect()
    }

    /// Plays a `*.forecast.ron` from the clock's hour; `""` stops the one playing. Whether it
    /// did.
    pub fn set_forecast(&mut self, path: &str) -> bool {
        // SAFETY: `path` is valid for its length.
        self.has_weather_map()
            && unsafe {
                (self.api().weather_forecast_set)(self.raw.host, path.as_ptr().cast(), path.len())
            }
    }

    /// The season the date and the latitude make. `None` without weather.
    pub fn season(&self) -> Option<SeasonInfo> {
        if !self.has_weather_map() {
            return None;
        }
        let mut out = AckeeSeason::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().season_get)(self.raw.host, &mut out) };
        found.then_some(SeasonInfo {
            season: match out.season {
                ACKEE_SEASON_SUMMER => Season::Summer,
                ACKEE_SEASON_AUTUMN => Season::Autumn,
                ACKEE_SEASON_WINTER => Season::Winter,
                _ => Season::Spring,
            },
            progress: out.progress,
            warmth: out.warmth,
        })
    }
}

impl Context<'_> {
    /// Whether the engine switches the lens drops from gameplay (ABI 1.49).
    pub fn has_lens_drops(&self) -> bool {
        self.api().abi_minor >= ACKEE_LENS_DROPS_MINOR
    }

    /// Lets the weather's drops run down the camera's lens, or stops them (they are on until
    /// this says otherwise, where the scene's sky events ask for them).
    pub fn set_lens_drops(&mut self, enabled: bool) {
        if self.has_lens_drops() {
            // SAFETY: a plain call.
            unsafe { (self.api().weather_lens_drops_set)(self.raw.host, enabled) };
        }
    }

    /// Whether the lens drops are on; false without weather and on an older engine.
    pub fn lens_drops(&self) -> bool {
        // SAFETY: a plain call.
        self.has_lens_drops() && unsafe { (self.api().weather_lens_drops_get)(self.raw.host) }
    }
}
