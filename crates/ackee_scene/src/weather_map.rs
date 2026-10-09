//! What a scene says about weather that varies over the world (Phase 53).
//!
//! The global weather (ADR 0045) is the base of a field over the world. Over it:
//!
//! - a `weather_volume` entity section overrides it inside a box or a sphere, with a priority
//!   and a falloff: a desert that stays dry, a summit that snows;
//! - a `storm_cell` entity section, or a storm a forecast spawns, is a moving cell of cloud,
//!   rain, wind and lightning that drifts with the wind, grows, holds and decays;
//! - a `*.forecast.ron` sequences presets and storms over days, by the clock or by a seeded
//!   draw;
//! - `climate` in the weather section makes temperature follow the clock, the season and the
//!   altitude, and humidity follow the rain.
//!
//! Every one of them is optional and absent by default, so a scene with only presets has the
//! weather it had.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::format::{PrecipitationKindDesc, SceneError};

/// The suffix of a forecast file.
pub const FORECAST_SUFFIX: &str = ".forecast.ron";

/// The kind of cloud overhead, which sets the deck's density profile and its height.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloudTypeDesc {
    /// A low, flat, even sheet.
    Stratus,
    /// Heaped fair-weather cloud: the deck the engine has always drawn.
    #[default]
    Cumulus,
    /// A storm tower, from a low base to the top of the troposphere.
    Cumulonimbus,
}

impl CloudTypeDesc {
    /// The type as a number the field blends: 0 stratus, 1 cumulus, 2 cumulonimbus.
    pub fn index(self) -> f32 {
        match self {
            Self::Stratus => 0.0,
            Self::Cumulus => 1.0,
            Self::Cumulonimbus => 2.0,
        }
    }

    /// The nearest type to a blended number.
    pub fn from_index(value: f32) -> Self {
        if value < 0.5 {
            Self::Stratus
        } else if value < 1.5 {
            Self::Cumulus
        } else {
            Self::Cumulonimbus
        }
    }
}

/// What a volume says the weather is inside it. A field left out is the weather outside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherOverrideDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud_cover: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud_type: Option<CloudTypeDesc>,
    /// How hard it falls, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precipitation: Option<f32>,
    /// What falls. `Auto` is whatever the temperature makes of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<PrecipitationKindDesc>,
    /// Degrees Celsius.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub humidity: Option<f32>,
    /// Degrees clockwise from north the wind blows towards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind_direction: Option<f32>,
    /// Metres a second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind_speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog_density: Option<f32>,
}

/// Where a weather volume applies, centred on its entity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WeatherVolumeShapeDesc {
    /// A box of these half extents, turned with the entity.
    Box { half_extents: [f32; 3] },
    /// A sphere of this radius.
    Sphere { radius: f32 },
}

impl Default for WeatherVolumeShapeDesc {
    fn default() -> Self {
        Self::Box {
            half_extents: [100.0, 100.0, 100.0],
        }
    }
}

/// A `weather_volume` entity section: the weather inside a shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherVolumeDesc {
    pub shape: WeatherVolumeShapeDesc,
    /// Higher volumes are laid over lower ones where they overlap.
    pub priority: i32,
    /// Metres outside the shape over which it fades to nothing.
    pub falloff: f32,
    pub weather: WeatherOverrideDesc,
}

impl Default for WeatherVolumeDesc {
    fn default() -> Self {
        Self {
            shape: WeatherVolumeShapeDesc::default(),
            priority: 0,
            falloff: 50.0,
            weather: WeatherOverrideDesc::default(),
        }
    }
}

/// A storm cell: a moving disc of cloud, rain, wind and lightning, strongest at its centre.
///
/// As a `storm_cell` entity section it starts where the entity stands when the scene loads;
/// a forecast spawns them where and when it says.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StormCellDesc {
    /// Metres from its centre to where it ends.
    pub radius: f32,
    /// Its rain at its centre at its height, 0 to 1.
    pub precipitation: f32,
    /// Strikes a minute at its centre at its height.
    pub lightning_rate: f32,
    /// Metres a second it adds to the wind at its centre at its height.
    pub wind: f32,
    /// Seconds it takes to build.
    pub grow: f32,
    /// Seconds it holds at its height.
    pub hold: f32,
    /// Seconds it takes to die away.
    pub decay: f32,
    /// How fast it drifts, as a share of the wind where it is.
    pub drift: f32,
    /// Degrees Celsius its downdraught takes off the temperature at its centre.
    pub chill: f32,
}

impl Default for StormCellDesc {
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

impl StormCellDesc {
    /// Seconds from birth to gone.
    pub fn lifetime(&self) -> f32 {
        self.grow.max(0.0) + self.hold.max(0.0) + self.decay.max(0.0)
    }

    /// How built it is `age` seconds after it was born, 0 to 1: rising over `grow`, holding,
    /// falling over `decay`, smoothstepped at both ends.
    pub fn strength(&self, age: f32) -> f32 {
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        if age < 0.0 {
            return 0.0;
        }
        if age < self.grow {
            return smooth(age / self.grow.max(1e-3));
        }
        let held = age - self.grow;
        if held < self.hold {
            return 1.0;
        }
        let fading = held - self.hold;
        1.0 - smooth(fading / self.decay.max(1e-3))
    }
}

/// One step of a forecast: at `day` and `hour`, take `preset` over `transition` seconds (or
/// the preset's own transition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForecastEntryDesc {
    /// Days after the forecast starts, 0 for the first.
    #[serde(default)]
    pub day: u32,
    pub hour: f32,
    pub preset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<f32>,
}

/// A storm a forecast spawns at `day` and `hour`, centred at `at` (world X, Z).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForecastStormDesc {
    #[serde(default)]
    pub day: u32,
    pub hour: f32,
    pub at: [f32; 2],
    #[serde(default)]
    pub cell: StormCellDesc,
}

/// Weather drawn from a seeded stream rather than written down: every `every_hours`, a
/// preset chosen by its odds and, with `storm_chance`, a storm somewhere upwind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForecastRandomDesc {
    pub every_hours: f32,
    /// Presets and their odds (any positive weights).
    pub presets: Vec<(String, f32)>,
    #[serde(default)]
    pub storm_chance: f32,
    #[serde(default)]
    pub storm: StormCellDesc,
    /// How far upwind of the world's origin a drawn storm is born, metres.
    #[serde(default = "storm_distance")]
    pub storm_distance: f32,
    /// Seconds each drawn preset takes to arrive.
    #[serde(default = "random_transition")]
    pub transition: f32,
}

fn storm_distance() -> f32 {
    1500.0
}

fn random_transition() -> f32 {
    120.0
}

/// `*.forecast.ron`: the weather over days.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ForecastDesc {
    pub entries: Vec<ForecastEntryDesc>,
    pub storms: Vec<ForecastStormDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub random: Option<ForecastRandomDesc>,
    /// Days after which the written entries and storms start again; none to play them once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_days: Option<u32>,
}

impl ForecastDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|e| SceneError::Io {
            path: path.to_owned(),
            source: e,
        })?;
        Self::parse(&text).map_err(|message| SceneError::Parse {
            path: path.to_owned(),
            message,
        })
    }
}

/// How temperature and humidity behave, in the weather section. Without it the temperature is
/// the preset's everywhere and humidity follows nothing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClimateDesc {
    /// Degrees between the coldest hour (before dawn) and the warmest (mid-afternoon).
    pub diurnal_range: f32,
    /// Degrees lost a kilometre up (6.5 is the standard atmosphere).
    pub lapse_rate: f32,
    /// The height the weather's temperature is the temperature at, metres.
    pub sea_level: f32,
    /// Degrees between midsummer and midwinter, from the date and the latitude (Phase 53e).
    pub season_range: f32,
    /// The air's humidity with nothing falling, 0 to 1.
    pub humidity: f32,
}

impl Default for ClimateDesc {
    fn default() -> Self {
        Self {
            diurnal_range: 8.0,
            lapse_rate: 6.5,
            sea_level: 0.0,
            season_range: 0.0,
            humidity: 0.6,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_storm_builds_holds_and_dies() {
        let cell = StormCellDesc {
            grow: 10.0,
            hold: 20.0,
            decay: 10.0,
            ..Default::default()
        };
        assert_eq!(cell.strength(-1.0), 0.0);
        assert_eq!(cell.strength(0.0), 0.0);
        assert!((cell.strength(5.0) - 0.5).abs() < 1e-6);
        assert_eq!(cell.strength(15.0), 1.0);
        assert!((cell.strength(35.0) - 0.5).abs() < 1e-6);
        assert_eq!(cell.strength(40.0), 0.0);
        assert_eq!(cell.lifetime(), 40.0);
    }

    #[test]
    fn a_forecast_parses() {
        let forecast = ForecastDesc::parse(
            r#"(
                entries: [(hour: 6.0, preset: "clear"), (day: 1, hour: 14.0, preset: "storm", transition: Some(300.0))],
                storms: [(hour: 15.0, at: (-2000.0, 0.0), cell: (radius: 800.0))],
                random: Some((every_hours: 6.0, presets: [("clear", 3.0), ("overcast", 1.0)], storm_chance: 0.2)),
                repeat_days: Some(2),
            )"#,
        )
        .unwrap();
        assert_eq!(forecast.entries.len(), 2);
        assert_eq!(forecast.storms[0].cell.radius, 800.0);
        assert_eq!(forecast.random.as_ref().unwrap().storm_distance, 1500.0);
    }
}
