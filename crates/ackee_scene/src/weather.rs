//! Weather presets: `*.weather.ron`.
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

use std::path::Path;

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
