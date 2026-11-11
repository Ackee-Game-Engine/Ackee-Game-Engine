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
//! A volume can be felt by some entities and not others (Phase 54a): its `affects` is a
//! gameplay tag query, and `weather_for` an entity answers with the volumes its tags match.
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherVolumeDesc {
    pub shape: WeatherVolumeShapeDesc,
    /// Higher volumes are laid over lower ones where they overlap.
    pub priority: i32,
    /// Metres outside the shape over which it fades to nothing.
    pub falloff: f32,
    pub weather: WeatherOverrideDesc,
    /// Who feels it (Phase 54a), as a gameplay tag query's text: `"Faction.Undead"` rains
    /// only on the undead, `"!Status.Sheltered"` on everyone but the sheltered. A place with
    /// no entity there (the ground, the sky over the camera, `weather_at`) has no tags, so a
    /// volume that asks for a tag is felt only by entities that carry it, through
    /// `weather_for`, and one that only excludes is felt everywhere else as before. Empty
    /// (the default), everyone and everywhere.
    #[serde(
        with = "ackee_gameplay::tags::query_text",
        skip_serializing_if = "ackee_gameplay::tags::TagQuery::is_empty"
    )]
    pub affects: ackee_gameplay::tags::TagQuery,
}

impl Default for WeatherVolumeDesc {
    fn default() -> Self {
        Self {
            shape: WeatherVolumeShapeDesc::default(),
            priority: 0,
            falloff: 50.0,
            weather: WeatherOverrideDesc::default(),
            affects: Default::default(),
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
    /// Per-season multipliers on a preset's odds, by preset name: spring, summer, autumn,
    /// winter. A preset not named keeps its odds all year.
    #[serde(default)]
    pub season_odds: Vec<(String, [f32; 4])>,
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

/// A colour that changes with the seasons (Phase 53e): the engine sets the material parameter
/// `parameter` to the four colours blended by the season, so every terrain layer
/// (`albedo_parameter`), material (`base_color_parameter`) and foliage layer
/// (`tint_parameter`) that names it turns with the year.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeasonalTintDesc {
    pub parameter: String,
    /// Linear RGB multipliers in the middle of each season.
    pub spring: [f32; 3],
    pub summer: [f32; 3],
    pub autumn: [f32; 3],
    pub winter: [f32; 3],
}

impl SeasonalTintDesc {
    /// The colour at `season`: 0 mid-spring, 1 mid-summer, 2 mid-autumn, 3 mid-winter, and
    /// between them a smooth blend of the two either side (wrapping winter to spring).
    pub fn at(&self, season: f32) -> [f32; 3] {
        let colours = [self.spring, self.summer, self.autumn, self.winter];
        let t = season.rem_euclid(4.0);
        let i = t.floor() as usize % 4;
        let f = t - t.floor();
        let f = f * f * (3.0 - 2.0 * f);
        let (a, b) = (colours[i], colours[(i + 1) % 4]);
        [
            a[0] + (b[0] - a[0]) * f,
            a[1] + (b[1] - a[1]) * f,
            a[2] + (b[2] - a[2]) * f,
        ]
    }
}

/// Seasons (Phase 53e), in the weather section.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SeasonsDesc {
    /// The season by hand, 0 mid-spring to 3 mid-winter; none to follow the date and the
    /// latitude.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<f32>,
    pub tints: Vec<SeasonalTintDesc>,
    /// Named particle emitters whose rate is scaled by the season: falling leaves in autumn,
    /// blossom in spring. Spring, summer, autumn, winter.
    pub particles: Vec<(String, [f32; 4])>,
}

/// Surfaces that change (Phase 53f), in the weather section: what the surface grid does beyond
/// wetting, puddling and snowing over the ground. Every part is off without the section, and
/// a scene without it keeps the surface state it had to the bit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SurfaceFeaturesDesc {
    /// Footprints and wheels leave ruts in wet ground that rain smooths away over
    /// `mud_smoothing_seconds` of full rain and drying does not.
    pub mud: bool,
    pub mud_smoothing_seconds: f32,
    /// Snow lies on the upward faces of whatever is topmost under the open sky -- roofs,
    /// walls, crates -- and not only on the ground: the grid finds the top of the static world
    /// over each cell and the shading puts that cell's open-sky snow on faces at its height.
    pub mesh_snow: bool,
    /// Falling snow is carried by the wind into the lee of walls and off the ground in front of
    /// them: deeper downwind of an obstacle for about `drift_reach` times its height.
    pub drifts: bool,
    pub drift_reach: f32,
    /// A deep-snow heightfield around the camera that characters and bodies plough through.
    pub deep_snow: Option<DeepSnowDesc>,
}

impl Default for SurfaceFeaturesDesc {
    fn default() -> Self {
        Self {
            mud: false,
            mud_smoothing_seconds: 120.0,
            mesh_snow: false,
            drifts: false,
            drift_reach: 6.0,
            deep_snow: None,
        }
    }
}

/// Deep snow (Phase 53f): a fine heightfield of the snow's surface over the ground around the
/// camera, which whatever stands in it ploughs a trench through and piles up beside.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeepSnowDesc {
    /// The deepest snow the heightfield holds, metres.
    pub max_depth: f32,
    /// How much of the snow a plough leaves under itself, packed down, 0 to 1.
    pub packed: f32,
    /// How much of what it pushes aside piles up beside the trench rather than packing, 0 to 1.
    pub berm: f32,
    /// How hard a full depth of it holds back what wades through, 0 to 1: what
    /// `SurfaceGrid::deep_snow_resistance_at` answers at `max_depth`.
    pub resistance: f32,
}

impl Default for DeepSnowDesc {
    fn default() -> Self {
        Self {
            max_depth: 1.5,
            packed: 0.15,
            berm: 0.5,
            resistance: 0.6,
        }
    }
}

/// What a save keeps of the deep snow (Phase 53f): the window's corner cell and every run of
/// cells where something was ploughed out or piled up, as (first cell, [ploughed, piled]
/// metres per cell). Absent in every hand-written scene.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeepSnowSaveDesc {
    pub base: [i32; 2],
    pub runs: Vec<(u32, Vec<[f32; 2]>)>,
}

/// The sky's events and the storm's variety (Phase 53g), in the weather section. Without it
/// the sky is the sky it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyEventsDesc {
    /// Rainbows where it rains with the sun low behind the viewer.
    pub rainbows: bool,
    /// How much high cirrus there is in fair weather, 0 to 1.
    pub cirrus: f32,
    /// How strong the band of distant cloud along the horizon is under a deck, 0 to 1.
    pub horizon_band: f32,
    /// Rain drops on the camera's lens while it is out in the rain.
    pub lens_drops: bool,
    /// The top of a cumulonimbus tower, metres; the deck rises to it as the cloud type does.
    pub cumulonimbus_top: f32,
    /// Thunder within `far_distance` metres and beyond it: one of each list, chosen by the
    /// bolt's seed. Empty lists fall back on the weather's `thunder`.
    pub thunder_near: Vec<String>,
    pub thunder_far: Vec<String>,
    pub far_distance: f32,
}

impl Default for SkyEventsDesc {
    fn default() -> Self {
        Self {
            rainbows: true,
            cirrus: 0.0,
            horizon_band: 0.0,
            lens_drops: false,
            cumulonimbus_top: 11_000.0,
            thunder_near: Vec::new(),
            thunder_far: Vec::new(),
            far_distance: 1_500.0,
        }
    }
}

impl SkyEventsDesc {
    /// The thunder a bolt `distance` metres off with seed `seed` plays, from the lists.
    pub fn thunder(&self, distance: f32, seed: u64) -> Option<&str> {
        let list = if distance < self.far_distance {
            &self.thunder_near
        } else {
            &self.thunder_far
        };
        let list = if list.is_empty() {
            if self.thunder_near.is_empty() {
                &self.thunder_far
            } else {
                &self.thunder_near
            }
        } else {
            list
        };
        (!list.is_empty()).then(|| list[(seed % list.len() as u64) as usize].as_str())
    }
}

/// The deck a cloud type makes of the scene's (Phase 53g): `(bottom, top, detail)` for a deck
/// from `bottom` to `top` at its `detail`, blended by `cloud_type` (0 stratus, 1 cumulus, 2
/// cumulonimbus). Stratus is a low, smooth third of the deck; cumulus is the deck as written;
/// cumulonimbus towers to `cumulonimbus_top`.
pub fn deck_for_type(
    bottom: f32,
    top: f32,
    detail: f32,
    cloud_type: f32,
    cumulonimbus_top: f32,
) -> (f32, f32, f32) {
    let t = cloud_type.clamp(0.0, 2.0);
    if t <= 1.0 {
        let stratus_top = bottom + (top - bottom) * 0.35;
        let k = 1.0 - t;
        (
            bottom,
            top + (stratus_top - top) * k,
            detail * (1.0 - 0.5 * k),
        )
    } else {
        let k = t - 1.0;
        (bottom, top + (cumulonimbus_top.max(top) - top) * k, detail)
    }
}

/// What kind of wind a motor makes (Phase 53d).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum WindMotorKindDesc {
    /// Along the entity's −Z (its forward), like a fan or a tunnel's draught.
    #[default]
    Directional,
    /// Out from the entity (in, for a negative strength), like a blast or a drain.
    Omni,
    /// Round the entity's +Y, counter-clockwise seen from above, with `pull` drawing in toward
    /// the axis: a dust devil, a tornado.
    Vortex { pull: f32 },
}

/// A `wind_motor` entity section: a source of wind added to the field around it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindMotorDesc {
    pub kind: WindMotorKindDesc,
    /// Metres a second at full strength.
    pub strength: f32,
    /// Metres from the entity to where it ends.
    pub radius: f32,
    /// Metres at its edge over which it fades.
    pub falloff: f32,
}

impl Default for WindMotorDesc {
    fn default() -> Self {
        Self {
            kind: WindMotorKindDesc::Directional,
            strength: 5.0,
            radius: 10.0,
            falloff: 3.0,
        }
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
    /// Whether gusts travel downwind as fronts (Phase 53d) rather than gusting everywhere at
    /// once.
    pub gust_fronts: bool,
}

impl Default for ClimateDesc {
    fn default() -> Self {
        Self {
            diurnal_range: 8.0,
            lapse_rate: 6.5,
            sea_level: 0.0,
            season_range: 0.0,
            humidity: 0.6,
            gust_fronts: true,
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

    #[test]
    fn a_tint_is_its_seasons_colour_mid_season_and_blends_between() {
        let tint = SeasonalTintDesc {
            parameter: "leaves".into(),
            spring: [0.6, 1.0, 0.5],
            summer: [0.4, 0.8, 0.3],
            autumn: [1.0, 0.5, 0.1],
            winter: [0.5, 0.45, 0.4],
        };
        assert_eq!(tint.at(1.0), tint.summer);
        assert_eq!(tint.at(3.0), tint.winter);
        assert_eq!(tint.at(4.0), tint.spring);
        let between = tint.at(1.5);
        assert!(between[0] > 0.4 && between[0] < 1.0);
        assert_eq!(tint.at(3.5)[1], (tint.winter[1] + tint.spring[1]) / 2.0);
    }

    #[test]
    fn cumulonimbus_reaches_its_stated_top_and_thunder_varies() {
        assert_eq!(
            deck_for_type(1500.0, 3000.0, 1.0, 1.0, 11_000.0),
            (1500.0, 3000.0, 1.0)
        );
        assert_eq!(
            deck_for_type(1500.0, 3000.0, 1.0, 2.0, 11_000.0).1,
            11_000.0
        );
        let stratus = deck_for_type(1500.0, 3000.0, 1.0, 0.0, 11_000.0);
        assert!((stratus.1 - 2025.0).abs() < 1e-3 && stratus.2 == 0.5);
        let sky = SkyEventsDesc {
            thunder_near: vec!["crack_a.wav".into(), "crack_b.wav".into()],
            thunder_far: vec!["rumble.wav".into()],
            ..Default::default()
        };
        assert_eq!(sky.thunder(300.0, 4), Some("crack_a.wav"));
        assert_eq!(sky.thunder(300.0, 5), Some("crack_b.wav"));
        assert_eq!(sky.thunder(4000.0, 5), Some("rumble.wav"));
        assert_eq!(SkyEventsDesc::default().thunder(10.0, 1), None);
    }
}
