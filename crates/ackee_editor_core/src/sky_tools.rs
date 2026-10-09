//! Skies in the editor (Phase 50b and 50g): a sky asset made from an image in one step, and a
//! sky used by the scene with its sun light matched to the image's sun.

use std::path::{Path, PathBuf};

use ackee_engine::asset::sky::{self, SkyAsset, SkyExposure, SkySun, SunMode};
use ackee_engine::core::math::{EulerRot, Quat, Vec3};
use ackee_engine::scene::format::{EntityDesc, LightDesc};

use crate::editor::Editor;
use crate::history::{self, Edit};

/// The illuminance a sky made with [`Editor::make_sky`] is calibrated to, in lux: a bright
/// day's, which the scene's exposure then takes down to the screen.
pub const DEFAULT_SKY_LUX: f32 = 20_000.0;

/// A scene's rotation (Euler degrees, as `TransformDesc` writes them) pointing a directional
/// light's forward (-Z) along `forward`.
pub fn light_rotation(forward: Vec3) -> [f32; 3] {
    let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, forward.normalize_or(Vec3::NEG_Y));
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

impl Editor {
    /// Sets the scene's computed sky and clouds to a preset (Phase 50e): a built-in one by
    /// name, or a `*.skypreset.ron` under the asset directory. One undo step.
    pub fn apply_sky_preset(&mut self, preset: &str) -> Result<(), String> {
        use ackee_engine::scene::sky_presets::{SkyPreset, built_in};
        let found = match built_in(preset) {
            Some(found) => found,
            None => {
                let path = self.asset_root().join(preset);
                let text = std::fs::read_to_string(&path)
                    .map_err(|_| format!("no sky preset `{preset}`"))?;
                SkyPreset::parse(&text).map_err(|e| format!("`{preset}`: {e}"))?
            }
        };
        let mut steps = vec![Edit::Environment {
            before: self.document().environment.clone(),
            after: found.apply(&self.document().environment),
        }];
        // The atmosphere, on the entity that carries the scene's, or a new one.
        let carrier = self
            .document()
            .entities
            .iter()
            .position(|e| e.sky_atmosphere.is_some());
        match carrier {
            Some(index) => {
                let path = vec![index];
                let before = history::entity_at(self.document(), &path)
                    .ok_or("no such entity")?
                    .clone();
                let mut after = before.clone();
                after.sky_atmosphere = Some(found.atmosphere);
                steps.push(Edit::Entity {
                    path,
                    before,
                    after,
                });
            }
            None => steps.push(Edit::Insert {
                path: vec![self.document().entities.len()],
                entity: EntityDesc {
                    name: Some("Sky".into()),
                    sky_atmosphere: Some(found.atmosphere),
                    ..Default::default()
                },
            }),
        }
        self.perform(Edit::Batch(steps), "Sky Preset", None)
    }

    /// Writes `<image>.sky.ron` beside an image (an HDRI under the asset directory): calibrated
    /// to `lux` with its sun extracted. Does not change the scene; the file is one undo step.
    pub fn make_sky(&mut self, image: &Path, lux: f32) -> Result<PathBuf, String> {
        let root = self.asset_root().to_path_buf();
        ackee_project::relative_to(image, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", image.display()))?;
        let name = image
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("the image has no name")?;
        let stem = name.split('.').next().unwrap_or(name);
        let path = image.with_file_name(format!("{stem}.sky.ron"));
        let asset = SkyAsset {
            image: sky::SkyImage::Equirectangular(name.to_owned()),
            exposure: SkyExposure::Lux(lux),
            sun: SunMode::Extract,
            ..Default::default()
        };
        let relative = ackee_project::relative_to(&path, &root).expect("beside the image");
        let before = std::fs::read_to_string(&path).ok();
        self.perform(
            Edit::File {
                path: PathBuf::from(&relative),
                before,
                after: Some(asset.to_ron()),
            },
            "Make Sky",
            None,
        )?;
        Ok(path)
    }

    /// Uses a sky asset as the scene's sky and, if it has a sun, turns the scene's sun light
    /// (the directional light flagged `sun`, made if there is none) to match: its direction,
    /// colour and illuminance. One undo step. The sun it matched.
    pub fn use_sky(&mut self, sky_path: &Path) -> Result<Option<SkySun>, String> {
        let root = self.asset_root().to_path_buf();
        let relative = ackee_project::relative_to(sky_path, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", sky_path.display()))?;
        let text = std::fs::read_to_string(sky_path)
            .map_err(|e| format!("`{}`: {e}", sky_path.display()))?;
        let asset = SkyAsset::parse(&text).map_err(|e| format!("`{relative}`: {e}"))?;
        let source = sky::load_source(&asset, sky_path)?;
        let sun = sky::sun(&asset, &source);

        let mut steps = Vec::new();
        let mut environment = self.document().environment.clone();
        environment.skybox = Some(relative);
        steps.push(Edit::Environment {
            before: self.document().environment.clone(),
            after: environment,
        });
        if let Some(sun) = sun {
            let matched = |light: &mut LightDesc| {
                light.sun = true;
                light.color = sun.color.to_array();
                light.temperature = 6500.0;
                light.intensity = sun.illuminance;
            };
            let existing = self
                .document()
                .entities
                .iter()
                .position(|e| e.directional_light.as_ref().is_some_and(|l| l.sun));
            match existing {
                Some(index) => {
                    let path = vec![index];
                    let before = history::entity_at(self.document(), &path)
                        .ok_or("no such entity")?
                        .clone();
                    let mut after = before.clone();
                    after.transform.rotation = light_rotation(-sun.direction);
                    matched(after.directional_light.as_mut().expect("found as one"));
                    steps.push(Edit::Entity {
                        path,
                        before,
                        after,
                    });
                }
                None => {
                    let mut light = LightDesc {
                        shadows: true,
                        ..Default::default()
                    };
                    matched(&mut light);
                    let mut entity = EntityDesc {
                        name: Some("Sun".into()),
                        directional_light: Some(light),
                        ..Default::default()
                    };
                    entity.transform.rotation = light_rotation(-sun.direction);
                    steps.push(Edit::Insert {
                        path: vec![self.document().entities.len()],
                        entity,
                    });
                }
            }
        }
        self.perform(Edit::Batch(steps), "Use Sky", None)?;
        Ok(sun)
    }
}
