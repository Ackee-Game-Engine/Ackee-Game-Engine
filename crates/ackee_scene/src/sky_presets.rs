//! Sky presets (Phase 50e): named parameter sets for the computed sky and its clouds.
//!
//! A preset is what the scene's `sky_atmosphere` (on the entity that carries it) and its
//! environment's `volumetric_clouds` say, and nothing else; applying one changes those two and
//! undoes as one edit. The six the engine knows
//! are [`BUILT_IN`]; a project can write more as `*.skypreset.ron` and the editor lists them
//! beside these.

use serde::{Deserialize, Serialize};

use crate::format::{AtmosphereDesc, EnvironmentDesc, VolumetricCloudsDesc};

/// A preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyPreset {
    pub atmosphere: AtmosphereDesc,
    /// `None` for a clear sky.
    pub clouds: Option<VolumetricCloudsDesc>,
}

impl Default for SkyPreset {
    fn default() -> Self {
        Self {
            atmosphere: AtmosphereDesc::default(),
            clouds: None,
        }
    }
}

impl SkyPreset {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a preset serializes")
    }

    /// The environment with this preset's clouds, everything else as it was. The atmosphere
    /// goes on the entity that carries the scene's `sky_atmosphere`.
    pub fn apply(&self, environment: &EnvironmentDesc) -> EnvironmentDesc {
        EnvironmentDesc {
            volumetric_clouds: self.clouds,
            ..environment.clone()
        }
    }
}

/// The presets every project has, by name.
pub const BUILT_IN: [&str; 6] = [
    "clear_noon",
    "golden_hour",
    "overcast",
    "desert_haze",
    "polar",
    "alien",
];

/// A built-in preset by name.
pub fn built_in(name: &str) -> Option<SkyPreset> {
    let earth = AtmosphereDesc::default();
    let cumulus = VolumetricCloudsDesc::default();
    Some(match name {
        // Hillaire's Earth, with fair-weather cumulus.
        "clear_noon" => SkyPreset {
            atmosphere: earth,
            clouds: Some(cumulus),
        },
        // More aerosol and a tighter forward glow: the warm, hazy light of a low sun.
        "golden_hour" => SkyPreset {
            atmosphere: AtmosphereDesc {
                mie: earth.mie * 2.5,
                mie_anisotropy: 0.85,
                ..earth
            },
            clouds: Some(VolumetricCloudsDesc {
                density: cumulus.density * 0.6,
                ..cumulus
            }),
        },
        // A low, dense deck and grey aerosol under it.
        "overcast" => SkyPreset {
            atmosphere: AtmosphereDesc {
                mie: earth.mie * 4.0,
                mie_anisotropy: 0.7,
                ..earth
            },
            clouds: Some(VolumetricCloudsDesc {
                bottom: 800.0,
                top: 3500.0,
                density: 0.03,
                detail: 0.7,
                ..cumulus
            }),
        },
        // Dust: much more aerosol, absorbing, held low, over sand.
        "desert_haze" => SkyPreset {
            atmosphere: AtmosphereDesc {
                mie: earth.mie * 6.0,
                mie_absorption: earth.mie_absorption * 3.0,
                mie_height: 2.0,
                ground_albedo: [0.55, 0.45, 0.32],
                ..earth
            },
            clouds: None,
        },
        // Clean air over snow, which lifts the whole sky.
        "polar" => SkyPreset {
            atmosphere: AtmosphereDesc {
                mie: earth.mie * 0.5,
                ground_albedo: [0.85, 0.88, 0.92],
                ..earth
            },
            clouds: Some(VolumetricCloudsDesc {
                density: cumulus.density * 0.4,
                bottom: 2500.0,
                top: 5000.0,
                ..cumulus
            }),
        },
        // Air that scatters red more than blue: a pink sky and a blue sunset.
        "alien" => SkyPreset {
            atmosphere: AtmosphereDesc {
                rayleigh: [
                    earth.rayleigh[2],
                    earth.rayleigh[1] * 0.8,
                    earth.rayleigh[0],
                ],
                ozone: [0.0; 3],
                ..earth
            },
            clouds: None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_preset_round_trips_and_applies() {
        for name in BUILT_IN {
            let preset = built_in(name).unwrap();
            assert_eq!(
                SkyPreset::parse(&preset.to_ron()).unwrap(),
                preset,
                "{name}"
            );
            let applied = preset.apply(&EnvironmentDesc::default());
            assert_eq!(applied.volumetric_clouds, preset.clouds);
            assert_eq!(
                applied.exposure,
                EnvironmentDesc::default().exposure,
                "the rest kept"
            );
        }
        assert!(built_in("nowhere").is_none());
        // The alien sky really is red-scattering.
        let alien = built_in("alien").unwrap().atmosphere;
        assert!(alien.rayleigh[0] > alien.rayleigh[2]);
    }
}
