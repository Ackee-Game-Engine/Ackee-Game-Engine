//! Weather presets (`*.weather.ron`) and the solar model behind the time of day.
//!
//! A preset is a named weather -- clear, overcast, drizzle, storm, blizzard, fog -- written as
//! the targets every field should move to and the look the frame should have while it holds.
//! Gameplay asks for one by name and the state walks there over a transition, which is what
//! makes "a storm rolls in over two minutes" one call rather than ten.
//!
//! The look half is a [`RenderProfile`], the same override type a `*.volume.ron` carries, and
//! for the same reason: the fields are the scene's `environment` section's, a field left out
//! is a silence rather than an override, and the blend that lays it over the volumes is
//! [`crate::volume::blend`] again rather than a second one written for weather. A preset is
//! therefore a volume that follows the weather instead of the camera.
//!
//! Presets are ordinary asset files and are read through [`ackee_vfs`], so a cooked pack holds
//! them like any other loose file and a game finds them the same way whether it is running
//! from a directory or from a pack. The one thing to know about shipping is that the walk in
//! [`preset_candidates`] goes *above* the asset directory to find the engine's own
//! `content/weather`, and the cook packs the asset directory only: a game that ships the
//! presets has a `content/weather` of its own inside its assets.
//!
//! [`sun_direction`] and [`moon_direction`] are the other half of the module: where the clock,
//! the latitude and the date put the two bodies. They live this far down the crate graph
//! because three unrelated customers need the same answer -- `ackee_engine::weather` turns the
//! lights flagged `sun` and `moon` with them every frame, `ackee_bake` places the sun for a
//! time-of-day probe keyframe, and the editor draws the day's arc -- and two of those cannot
//! see the engine. `ackee_engine::weather` re-exports them under the names its callers know.

use std::path::Path;

use ackee_core::math::Vec3;
use serde::{Deserialize, Serialize};

use crate::format::{PrecipitationDesc, SceneError, StormDesc, WindDesc};
use crate::volume::RenderProfile;

/// The suffix of a weather preset file.
pub const PRESET_SUFFIX: &str = ".weather.ron";

/// Where the engine looks for a preset named rather than pointed at.
pub const PRESET_DIR: &str = "content/weather";

/// `*.weather.ron`: where a named weather takes the state, and how the frame looks there.
///
/// Every target is optional and a missing one is a silence: a `fog` preset that says nothing
/// about the wind leaves the wind alone, so presets can be layered by gameplay without each
/// one having to repeat the whole state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherPreset {
    /// Seconds the change takes when the caller has no opinion of its own. Weather is slow:
    /// the default is a minute, not a frame.
    pub transition: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud_cover: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precipitation: Option<PrecipitationDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_cover: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog_density: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<WindDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storm: Option<StormDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// What the frame looks like while this weather holds, over whatever the scene and the
    /// volumes already said. Blended in by how far the transition has come, so the exposure
    /// darkens as the storm arrives rather than when it is named.
    #[serde(skip_serializing_if = "RenderProfile::is_empty")]
    pub profile: RenderProfile,
}

impl Default for WeatherPreset {
    fn default() -> Self {
        Self {
            transition: 60.0,
            cloud_cover: None,
            precipitation: None,
            wetness: None,
            snow_cover: None,
            fog_density: None,
            wind: None,
            storm: None,
            temperature: None,
            profile: RenderProfile::default(),
        }
    }
}

impl WeatherPreset {
    /// Loads a preset file.
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("weather presets always serialize")
    }

    /// Whether the preset moves nothing and changes no setting.
    pub fn is_empty(&self) -> bool {
        self.cloud_cover.is_none()
            && self.precipitation.is_none()
            && self.wetness.is_none()
            && self.snow_cover.is_none()
            && self.fog_density.is_none()
            && self.wind.is_none()
            && self.storm.is_none()
            && self.temperature.is_none()
            && self.profile.is_empty()
    }
}

/// Where a preset called `name` might be, in the order the engine looks.
///
/// A name with a separator or the suffix already on it is a path the caller means literally,
/// relative to the asset directory; a bare `storm` is looked up in `content/weather` beside
/// the assets, beside the project, and in the directories above them -- the same walk the
/// character pack does, and for the same reason: a sample inside the repository finds the
/// engine's own presets, and a project copied out of it finds only its own.
pub fn preset_candidates(asset_root: &Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut candidates = Vec::new();
    let mut push = |path: std::path::PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    let looks_like_a_path =
        name.contains('/') || name.contains('\\') || name.ends_with(PRESET_SUFFIX);
    if looks_like_a_path {
        push(asset_root.join(name));
        if !name.ends_with(PRESET_SUFFIX) {
            push(asset_root.join(format!("{name}{PRESET_SUFFIX}")));
        }
        return candidates;
    }
    let file = format!("{name}{PRESET_SUFFIX}");
    push(asset_root.join(PRESET_DIR).join(&file));
    for parent in asset_root.ancestors().skip(1) {
        push(parent.join(PRESET_DIR).join(&file));
    }
    candidates
}

/// The first candidate that exists, loaded.
///
/// The error names what was looked for rather than the last thing that failed, because "no
/// preset `storm`" with the directories listed is the sentence that gets someone unstuck.
pub fn load_preset(asset_root: &Path, name: &str) -> Result<WeatherPreset, String> {
    let candidates = preset_candidates(asset_root, name);
    for path in &candidates {
        if ackee_vfs::is_file(path) {
            return WeatherPreset::load(path).map_err(|error| error.to_string());
        }
    }
    let looked: Vec<String> = candidates
        .iter()
        .take(3)
        .map(|path| format!("`{}`", path.display()))
        .collect();
    Err(format!(
        "no weather preset `{name}`: there is no such file at {}",
        looked.join(", ")
    ))
}

/// Earth's axial tilt, in degrees: how far the sun swings north and south over a year.
pub const AXIAL_TILT_DEGREES: f32 = 23.44;

/// The day of the year the engine's solar model puts the March equinox on, at noon.
///
/// The real one wanders between the 19th and the 21st of March with the leap cycle. Pinning it
/// makes the declination exactly zero at noon on day 80, which is what lets the elevation
/// there be exactly 90 degrees minus the latitude -- a number a test can hold the model to,
/// and a fact a level designer can rely on.
pub const EQUINOX_DAY: f32 = 79.5;

/// Days from one new moon to the next.
pub const SYNODIC_MONTH: f32 = 29.530_588;

/// How far north or south of the equator the sun stands, in radians.
///
/// The textbook approximation: the sun runs round the ecliptic once a year and its declination
/// is the arcsine of the tilt's sine times the sine of how far round it has got. What this
/// model leaves out, on purpose:
///
/// - **the orbit is a circle.** The real one is slightly eccentric, which moves the solstices
///   by a day or so and is invisible in a game.
/// - **there is no equation of time.** Solar noon is 12:00 every day of the year rather than
///   wandering by a quarter of an hour, which is what "local solar time" in the field's
///   documentation means.
/// - **there are no time zones and no longitude.** A scene is at its own solar time.
/// - **the equinox is pinned to noon on day 80** ([`EQUINOX_DAY`]), so the declination there is
///   exactly zero.
///
/// The error against an almanac is well under a degree, which is smaller than the sun is wide.
pub fn solar_declination(date: u32, time_of_day: f32) -> f32 {
    let day = (date.clamp(1, 366) as f32 - 1.0) + time_of_day / 24.0;
    let ecliptic = std::f32::consts::TAU * (day - EQUINOX_DAY) / 365.24;
    (AXIAL_TILT_DEGREES.to_radians().sin() * ecliptic.sin()).asin()
}

/// The hour angle in radians: how far the sky has turned since solar noon.
pub(crate) fn hour_angle(time_of_day: f32) -> f32 {
    (time_of_day - 12.0) * 15.0f32.to_radians()
}

/// A body at this declination and hour angle, as a unit vector from the ground towards it.
///
/// Y is up, +X is east and -Z is north, which is the engine's world and the bearing
/// `Weather::wind_direction` is measured in.
pub(crate) fn celestial_direction(
    declination: f32,
    hour_angle: f32,
    latitude_degrees: f32,
) -> Vec3 {
    let phi = latitude_degrees.to_radians();
    let (sin_phi, cos_phi) = (phi.sin(), phi.cos());
    let (sin_dec, cos_dec) = (declination.sin(), declination.cos());
    let (sin_h, cos_h) = (hour_angle.sin(), hour_angle.cos());
    let sin_elevation = (sin_phi * sin_dec + cos_phi * cos_dec * cos_h).clamp(-1.0, 1.0);
    let elevation = sin_elevation.asin();
    // Azimuth clockwise from north. The `atan2` form rather than the `acos` one because the
    // latter loses the morning-or-afternoon half of the answer and is ill-conditioned at noon.
    let azimuth = (-sin_h * cos_dec).atan2(sin_dec * cos_phi - sin_phi * cos_dec * cos_h);
    let cos_elevation = elevation.cos();
    Vec3::new(
        cos_elevation * azimuth.sin(),
        sin_elevation,
        -cos_elevation * azimuth.cos(),
    )
}

/// Where the sun is, as a unit vector from the ground towards it.
pub fn sun_direction(time_of_day: f32, latitude_degrees: f32, date: u32) -> Vec3 {
    celestial_direction(
        solar_declination(date, time_of_day),
        hour_angle(time_of_day),
        latitude_degrees,
    )
}

/// Where the moon is, as a unit vector from the ground towards it.
///
/// A stand-in rather than an ephemeris, and a deliberately crude one: the moon is put opposite
/// the sun -- half a turn round the sky, at the sun's declination negated, which is where a
/// full moon is -- and then walked backwards by the synodic lag, 360 degrees over the 29.53
/// days of a lunar month, so it rises about fifty minutes later each night and the phase
/// implied by its angle to the sun is the phase the date should have. The epoch is the start
/// of day 1, which the model therefore makes a full moon.
///
/// What that leaves out is everything else: the 5.1-degree inclination of the lunar orbit, its
/// eccentricity, libration, parallax, and the fact that a real moon's declination does not
/// simply mirror the sun's away from full. A night sky wants a moon in a plausible place at a
/// plausible phase, and this puts one there for ten lines of arithmetic.
pub fn moon_direction(time_of_day: f32, latitude_degrees: f32, date: u32) -> Vec3 {
    let day = (date.clamp(1, 366) as f32 - 1.0) + time_of_day / 24.0;
    let lag = std::f32::consts::TAU * day / SYNODIC_MONTH;
    let angle = hour_angle(time_of_day) + std::f32::consts::PI - lag;
    celestial_direction(
        -solar_declination(date, time_of_day),
        angle,
        latitude_degrees,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_name_is_looked_for_in_content_weather_and_above_it() {
        let candidates = preset_candidates(Path::new("/games/island/assets"), "storm");
        assert_eq!(
            candidates.first().unwrap(),
            Path::new("/games/island/assets/content/weather/storm.weather.ron")
        );
        assert!(
            candidates
                .iter()
                .any(|c| c == Path::new("/games/content/weather/storm.weather.ron")),
            "{candidates:?}"
        );
    }

    #[test]
    fn a_path_is_taken_literally_against_the_assets() {
        let candidates = preset_candidates(Path::new("/games/island/assets"), "weather/mine");
        assert_eq!(
            candidates,
            [
                Path::new("/games/island/assets/weather/mine"),
                Path::new("/games/island/assets/weather/mine.weather.ron"),
            ]
        );
    }

    /// A preset round-trips through its own writer, which is what the editor will need and
    /// what keeps the six shipped files honest.
    #[test]
    fn a_preset_round_trips() {
        let preset = WeatherPreset {
            transition: 90.0,
            cloud_cover: Some(1.0),
            wind: Some(WindDesc {
                direction: 210.0,
                speed: 18.0,
                gustiness: 0.8,
            }),
            ..Default::default()
        };
        let again = WeatherPreset::parse(&preset.to_ron(), Path::new("test")).unwrap();
        assert_eq!(again, preset);
    }

    /// The six the engine ships, read the way the engine reads them. A comma out of place in
    /// one of them is a preset that silently does nothing at runtime, so it is caught here.
    #[test]
    fn the_shipped_presets_parse() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(PRESET_DIR);
        for name in ["clear", "overcast", "drizzle", "storm", "blizzard", "fog"] {
            let path = dir.join(format!("{name}{PRESET_SUFFIX}"));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let preset = WeatherPreset::parse(&text, &path).unwrap_or_else(|e| panic!("{e}"));
            assert!(!preset.is_empty(), "{name} changes nothing");
            assert!(preset.transition > 0.0, "{name} arrives instantly");
        }
        // And the one the storm tests ask for by name is found by the bare-name search, which
        // is the path a game actually takes.
        let found = load_preset(&dir.join("assets"), "storm").expect("the shipped storm");
        assert_eq!(found.storm.map(|s| s.lightning_rate), Some(6.0));
    }
}
