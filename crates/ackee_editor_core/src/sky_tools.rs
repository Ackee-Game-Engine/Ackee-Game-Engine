//! Skies in the editor (Phase 50b, 50e and 50g): a sky asset made from an image in one step, a
//! sky used by the scene with its sun light matched to the image's sun, the Sky panel's
//! drafts with their live preview, the presets' thumbnails, and the 360° view the Library and
//! the panel show a sky in.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::asset::ImageData;
use ackee_engine::asset::sky::{
    self, CookedSky, SkyAsset, SkyExposure, SkySource, SkySun, SunMode,
};
use ackee_engine::core::math::{EulerRot, Quat, Vec3};
use ackee_engine::scene::format::{EntityDesc, LightDesc};

use crate::editor::Editor;
use crate::history::{self, Edit};

/// The illuminance a sky made with [`Editor::make_sky`] is calibrated to, in lux: a bright
/// day's, which the scene's exposure then takes down to the screen.
pub const DEFAULT_SKY_LUX: f32 = 20_000.0;

/// The backdrop's face size a draft is previewed at: enough for the viewport, quick to cook.
pub const PREVIEW_BACKDROP_SIZE: u32 = 512;

/// A scene's rotation (Euler degrees, as `TransformDesc` writes them) pointing a directional
/// light's forward (-Z) along `forward`.
pub fn light_rotation(forward: Vec3) -> [f32; 3] {
    let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, forward.normalize_or(Vec3::NEG_Y));
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

/// A change [`Editor::set_sky`] makes to a sky asset before it is used.
pub type SkyChange<'a> = &'a mut dyn FnMut(&mut SkyAsset) -> Result<(), String>;

/// A sky asset open for editing in the Sky panel (Phase 50g): the asset as it is being changed,
/// as it was last saved, and its image, read once so a change previews in moments.
#[derive(Clone)]
pub struct SkyDraft {
    /// Relative to the asset directory.
    pub path: String,
    pub asset: SkyAsset,
    pub saved: SkyAsset,
    source: Arc<SkySource>,
    /// The image at most a thousand texels across, which a preview reads: a 16K HDRI read
    /// whole for every slider step would not be live.
    preview_source: Arc<SkySource>,
}

/// An image no larger than a preview needs: an equirectangular one box-filtered down to at
/// most 1024 texels wide, a cube map resampled to at most 256 a face.
fn preview_source(source: &SkySource) -> SkySource {
    match source {
        SkySource::Equirectangular(image) if image.width > 1024 => {
            let factor = image.width.div_ceil(1024);
            let (width, height) = (image.width / factor, (image.height / factor).max(1));
            let mut rgb = Vec::with_capacity((width * height) as usize);
            for y in 0..height {
                for x in 0..width {
                    let mut sum = Vec3::ZERO;
                    for dy in 0..factor {
                        for dx in 0..factor {
                            let (sx, sy) =
                                (x * factor + dx, (y * factor + dy).min(image.height - 1));
                            sum += Vec3::from(image.rgb[(sy * image.width + sx) as usize]);
                        }
                    }
                    rgb.push((sum / (factor * factor) as f32).to_array());
                }
            }
            SkySource::Equirectangular(ackee_engine::asset::environment::HdrImage {
                width,
                height,
                rgb,
            })
        }
        SkySource::Cube(cube) if cube.size > 256 => SkySource::Cube(
            ackee_engine::asset::environment::CubeMap::from_fn(256, |d| cube.sample(d)),
        ),
        other => other.clone(),
    }
}

impl std::fmt::Debug for SkyDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyDraft")
            .field("path", &self.path)
            .field("asset", &self.asset)
            .finish_non_exhaustive()
    }
}

impl SkyDraft {
    /// Whether it has changes not written to its file.
    pub fn dirty(&self) -> bool {
        self.asset != self.saved
    }

    /// The draft cooked small, for the preview and the live viewport: the backdrop at most
    /// [`PREVIEW_BACKDROP_SIZE`] a face and coarse lighting, from a reduced copy of the image
    /// already read. Saving cooks the file exactly.
    pub fn preview(&self) -> Result<CookedSky, String> {
        self.asset.check()?;
        let asset = SkyAsset {
            backdrop_size: self.asset.backdrop_size.min(PREVIEW_BACKDROP_SIZE),
            specular_size: self.asset.specular_size.min(32),
            specular_mips: self.asset.specular_mips.min(5),
            samples: self.asset.samples.min(32),
            ..self.asset.clone()
        };
        Ok(sky::cook(&asset, &self.preview_source))
    }

    /// The sun the draft finds or is given, exposed: what using it would light the scene with.
    pub fn sun(&self) -> Option<SkySun> {
        sky::sun(&self.asset, &self.source)
    }
}

/// A sky as a picture looking out of the scene (Phase 50g): `yaw` degrees round from -Z
/// towards +X, `pitch` up, a lens `fov` degrees high, exposed by `ev` stops and tone mapped.
/// What the Library's 360° preview and the Sky panel draw, on the CPU.
pub fn panorama(
    sky: &CookedSky,
    yaw: f32,
    pitch: f32,
    fov: f32,
    size: (u32, u32),
    ev: f32,
) -> ImageData {
    sky::view(sky, yaw, pitch, fov, size, ev)
}

/// A sky preset's thumbnail (Phase 50e): its computed sky looking towards a sun low enough to
/// show its colours, from the horizon up, with its cloud deck sketched over it. On the CPU,
/// from the same model the GPU's tables are built from, so a thumbnail is the preset's air.
///
/// Through the model's tables
/// ([`AtmosphereTables`](ackee_engine::asset::atmosphere::AtmosphereTables)), not its
/// reference integrals: those are a million steps a pixel, which for the six presets the
/// editor shows was minutes. This is some tens of milliseconds a preset, and still more than
/// a frame, so whoever draws a strip of them asks from a thread of its own.
pub fn preset_thumbnail(
    preset: &ackee_engine::scene::sky_presets::SkyPreset,
    size: (u32, u32),
) -> ImageData {
    use ackee_engine::asset::atmosphere::{Atmosphere, AtmosphereTables};
    let a = &preset.atmosphere;
    let air = Atmosphere {
        rayleigh_scattering: a.rayleigh,
        rayleigh_height: a.rayleigh_height,
        mie_scattering: a.mie,
        mie_absorption: a.mie_absorption,
        mie_height: a.mie_height,
        mie_anisotropy: a.mie_anisotropy,
        ozone_absorption: a.ozone,
        ozone_centre: a.ozone_centre,
        ozone_width: a.ozone_width,
        ground_albedo: a.ground_albedo,
        planet_radius: a.planet_radius,
        atmosphere_height: a.atmosphere_height,
    };
    let air = AtmosphereTables::new(&air);
    // A sun twelve degrees up, ahead and a little to the side: high enough to light the sky,
    // low enough that the air's colour shows.
    let sun = Vec3::new(0.35, 12f32.to_radians().sin(), -1.0).normalize();
    let (width, height) = (size.0.max(1), size.1.max(1));
    let cover = preset
        .clouds
        .map_or(0.0, |c| (c.density * 40.0).clamp(0.0, 0.9));
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        // From the horizon at the bottom to 70 degrees up at the top.
        let elevation = (1.0 - (y as f32 + 0.5) / height as f32) * 70f32.to_radians();
        for x in 0..width {
            let azimuth = ((x as f32 + 0.5) / width as f32 - 0.5) * 100f32.to_radians();
            let view = Vec3::new(
                elevation.cos() * azimuth.sin(),
                elevation.sin(),
                -elevation.cos() * azimuth.cos(),
            );
            // The sky as a 20 klx sun would light it, exposed to sit about mid-grey.
            let mut radiance = air.radiance(a.altitude.max(0.0), view, sun) * 20.0 * 0.6;
            if cover > 0.0 {
                let cloud = cloud_sketch(view, cover);
                let grey =
                    Vec3::splat(radiance.dot(Vec3::new(0.2126, 0.7152, 0.0722)) * 1.4 + 0.25);
                radiance = radiance.lerp(grey, cloud);
            }
            rgba8.extend([
                encode(radiance.x),
                encode(radiance.y),
                encode(radiance.z),
                255,
            ]);
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// A plain filmic curve, then sRGB, to eight bits.
fn encode(v: f32) -> u8 {
    let mapped = v.max(0.0) / (1.0 + v.max(0.0));
    let srgb = if mapped <= 0.003_130_8 {
        mapped * 12.92
    } else {
        1.055 * mapped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// How much of a deck covering `cover` of the sky is in front of `view`: lumps from two
/// octaves of noise on a flat layer overhead.
fn cloud_sketch(view: Vec3, cover: f32) -> f32 {
    if view.y <= 0.02 {
        return cover;
    }
    // Where the view meets a layer a kilometre up, in kilometres.
    let at = Vec3::new(view.x, 0.0, view.z) / view.y;
    let noise = |x: f32, z: f32| {
        ((x * 12.9898 + z * 78.233).sin() * 43_758.547)
            .fract()
            .abs()
    };
    let smooth = |x: f32, z: f32| {
        let (ix, iz) = (x.floor(), z.floor());
        let (fx, fz) = (x - ix, z - iz);
        let (ux, uz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
        let bottom = noise(ix, iz) + (noise(ix + 1.0, iz) - noise(ix, iz)) * ux;
        let top = noise(ix, iz + 1.0) + (noise(ix + 1.0, iz + 1.0) - noise(ix, iz + 1.0)) * ux;
        bottom + (top - bottom) * uz
    };
    let field = 0.6 * smooth(at.x * 1.5, at.z * 1.5) + 0.4 * smooth(at.x * 4.0, at.z * 4.0);
    ((field - (1.0 - cover)) / 0.15).clamp(0.0, 1.0)
}

/// The step that matches the scene's sun light to `sun`: the light flagged `sun` turned and
/// lit to it, or a new one.
fn sun_step(editor: &Editor, sun: SkySun) -> Result<Edit, String> {
    let matched = |light: &mut LightDesc| {
        light.sun = true;
        light.color = sun.color.to_array();
        light.temperature = 6500.0;
        light.intensity = sun.illuminance;
    };
    let existing = editor
        .document()
        .entities
        .iter()
        .position(|e| e.directional_light.as_ref().is_some_and(|l| l.sun));
    Ok(match existing {
        Some(index) => {
            let path = vec![index];
            let before = history::entity_at(editor.document(), &path)
                .ok_or("no such entity")?
                .clone();
            let mut after = before.clone();
            after.transform.rotation = light_rotation(-sun.direction);
            matched(after.directional_light.as_mut().expect("found as one"));
            Edit::Entity {
                path,
                before,
                after,
            }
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
            Edit::Insert {
                path: vec![editor.document().entities.len()],
                entity,
            }
        }
    })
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

    /// The sky asset [`Editor::make_sky`] writes for an image -- calibrated to `lux`, its sun
    /// extracted -- where it would go, and its path under the asset directory.
    fn sky_for_image(&self, image: &Path, lux: f32) -> Result<(PathBuf, String, SkyAsset), String> {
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
        Ok((path, relative, asset))
    }

    /// Writes `<image>.sky.ron` beside an image (an HDRI under the asset directory): calibrated
    /// to `lux` with its sun extracted. Does not change the scene; the file is one undo step.
    pub fn make_sky(&mut self, image: &Path, lux: f32) -> Result<PathBuf, String> {
        let (path, relative, asset) = self.sky_for_image(image, lux)?;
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

    /// The steps that make a sky asset the scene's sky and, if it has a sun, turn the scene's
    /// sun light (the directional light flagged `sun`, made if there is none) to match.
    fn use_sky_steps(
        &self,
        relative: &str,
        asset: &SkyAsset,
        source: &SkySource,
    ) -> Result<(Vec<Edit>, Option<SkySun>), String> {
        let sun = sky::sun(asset, source);
        let mut environment = self.document().environment.clone();
        environment.skybox = Some(relative.to_owned());
        let mut steps = vec![Edit::Environment {
            before: self.document().environment.clone(),
            after: environment,
        }];
        if let Some(sun) = sun {
            steps.push(sun_step(self, sun)?);
        }
        Ok((steps, sun))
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
        let (steps, sun) = self.use_sky_steps(&relative, &asset, &source)?;
        self.perform(Edit::Batch(steps), "Use Sky", None)?;
        Ok(sun)
    }

    /// An HDRI under the asset directory as the scene's sky in one step (Phase 50g, the
    /// Library's "Use as Sky"): `<image>.sky.ron` written beside it, calibrated to `lux` with
    /// its sun extracted, made the scene's sky, and the scene's sun light matched to it. One
    /// undo step for the file, the sky and the light. The sky file and the sun it matched.
    pub fn use_image_as_sky(
        &mut self,
        image: &Path,
        lux: f32,
    ) -> Result<(PathBuf, Option<SkySun>), String> {
        let (_, _, asset) = self.sky_for_image(image, lux)?;
        self.create_sky(image, asset, true, "Use as Sky")
    }

    /// Writes a sky asset for an image (`asset`'s `image` is replaced by the image's name),
    /// beside it as `<image>.sky.ron`, and with `use_it` makes it the scene's sky with the
    /// scene's sun light matched to its sun: one undo step called `label`. MCP's `sky.create`.
    pub fn create_sky(
        &mut self,
        image: &Path,
        mut asset: SkyAsset,
        use_it: bool,
        label: &str,
    ) -> Result<(PathBuf, Option<SkySun>), String> {
        self.require_editing()?;
        let (path, relative, made) = self.sky_for_image(image, DEFAULT_SKY_LUX)?;
        asset.image = made.image;
        asset.check()?;
        let source = sky::load_source(&asset, &path)?;
        let file = Edit::File {
            path: PathBuf::from(&relative),
            before: std::fs::read_to_string(&path).ok(),
            after: Some(asset.to_ron()),
        };
        let mut all = vec![file];
        let sun = match use_it {
            true => {
                let (steps, sun) = self.use_sky_steps(&relative, &asset, &source)?;
                all.extend(steps);
                sun
            }
            false => sky::sun(&asset, &source),
        };
        self.perform(Edit::Batch(all), label, None)?;
        Ok((path, sun))
    }

    /// Opens a sky asset (relative to the asset directory) for the Sky panel: reads it and its
    /// image once.
    pub fn open_sky_draft(&self, relative: &str) -> Result<SkyDraft, String> {
        let file = self.asset_root().join(relative);
        let text = std::fs::read_to_string(&file).map_err(|e| format!("`{relative}`: {e}"))?;
        let asset = SkyAsset::parse(&text).map_err(|e| format!("`{relative}`: {e}"))?;
        let source = sky::load_source(&asset, &file)?;
        Ok(SkyDraft {
            path: relative.to_owned(),
            saved: asset.clone(),
            asset,
            preview_source: Arc::new(preview_source(&source)),
            source: Arc::new(source),
        })
    }

    /// Shows a draft in the viewport (Phase 50g's live viewport): if it is the scene's sky,
    /// the renderer draws its quick cook in place of the saved one until it is saved or
    /// dropped. The quick cook, for the panel's own preview.
    pub fn preview_sky_draft(&mut self, draft: &SkyDraft) -> Result<CookedSky, String> {
        let cooked = draft.preview()?;
        let is_scene_sky = self.environment().skybox.as_deref() == Some(draft.path.as_str());
        if is_scene_sky
            && let Some(renderer) = self
                .world_mut()
                .resource_mut::<ackee_engine::render::Renderer>()
        {
            renderer.set_sky(Some(&cooked));
        }
        Ok(cooked)
    }

    /// Writes a draft to its file, one undo step, and draws the scene with the sky as saved.
    pub fn save_sky_draft(&mut self, draft: &mut SkyDraft) -> Result<(), String> {
        draft.asset.check()?;
        let before = std::fs::read_to_string(self.asset_root().join(&draft.path)).ok();
        self.perform(
            Edit::File {
                path: PathBuf::from(&draft.path),
                before,
                after: Some(draft.asset.to_ron()),
            },
            "Edit Sky",
            None,
        )?;
        draft.saved = draft.asset.clone();
        Ok(())
    }

    /// Changes a sky asset's settings (Phase 50g, MCP's `sky.set`): `change` edits the asset
    /// read from `relative`, and the file is written as one undo step. When the sky is the
    /// scene's and has a sun, the scene's sun light is matched to it in the same step.
    pub fn edit_sky(
        &mut self,
        relative: &str,
        change: impl FnOnce(&mut SkyAsset),
    ) -> Result<(SkyAsset, Option<SkySun>), String> {
        let mut draft = self.open_sky_draft(relative)?;
        change(&mut draft.asset);
        draft.asset.check()?;
        let file = Edit::File {
            path: PathBuf::from(relative),
            before: std::fs::read_to_string(self.asset_root().join(relative)).ok(),
            after: Some(draft.asset.to_ron()),
        };
        let is_scene_sky = self.environment().skybox.as_deref() == Some(relative);
        let sun = draft.sun();
        let mut steps = vec![file];
        if is_scene_sky && let Some(sun) = sun {
            steps.push(sun_step(self, sun)?);
        }
        self.perform(Edit::Batch(steps), "Edit Sky", None)?;
        Ok((draft.asset, sun))
    }

    /// Makes a sky the scene's sky, changing it first (MCP's `sky.set`): `relative` is a sky
    /// asset or an image under the asset directory; `change`, for a sky asset, edits it. The
    /// file, the sky and the sun light matched to the sky's sun are one undo step. The asset as
    /// written (a sky asset) and its sun.
    pub fn set_sky(
        &mut self,
        relative: &str,
        change: Option<SkyChange<'_>>,
    ) -> Result<(Option<SkyAsset>, Option<SkySun>), String> {
        self.require_editing()?;
        let is_asset = relative.ends_with(".sky.ron");
        let mut steps = Vec::new();
        let mut written = None;
        let mut sun = None;
        if is_asset {
            let mut draft = self.open_sky_draft(relative)?;
            if let Some(change) = change {
                change(&mut draft.asset)?;
                draft.asset.check()?;
                steps.push(Edit::File {
                    path: PathBuf::from(relative),
                    before: std::fs::read_to_string(self.asset_root().join(relative)).ok(),
                    after: Some(draft.asset.to_ron()),
                });
            }
            sun = draft.sun();
            written = Some(draft.asset);
        } else if change.is_some() {
            return Err(format!(
                "`{relative}` is an image; make a sky asset of it to change it"
            ));
        }
        let mut environment = self.document().environment.clone();
        environment.skybox = Some(relative.to_owned());
        steps.push(Edit::Environment {
            before: self.document().environment.clone(),
            after: environment,
        });
        if let Some(sun) = sun {
            steps.push(sun_step(self, sun)?);
        }
        self.perform(Edit::Batch(steps), "Set Sky", None)?;
        Ok((written, sun))
    }

    /// Draws the scene's sky again from its file: after the file changed under it (an edit or
    /// an undo of one), or to drop a draft's preview.
    pub fn reload_sky(&mut self) {
        let environment = self.environment();
        let world = self.world_mut();
        world.remove_resource::<ackee_engine::game::LoadedSky>();
        ackee_engine::game::apply_environment(world, environment);
    }

    /// Captures the scene's reflection probes that name a `captured` file (Phase 50f): the
    /// scene drawn from each probe's centre with the editor's own renderer, prefiltered, and
    /// written beside the scene for the Downlevel tier. Like a light bake, the files are written
    /// rather than recorded as an undo step. A line for each probe captured.
    pub fn capture_reflections(&mut self) -> Result<Vec<String>, String> {
        self.require_editing()?;
        let root = self.asset_root().to_path_buf();
        // Prefiltered on the editor's tool device (Phase 57f): `auto` keeps the CPU.
        let device = self.tool_device;
        let captured = ackee_engine::reflection_capture::capture_probes_on(
            self.world_mut(),
            &root,
            device,
            false,
        )?;
        if captured.is_empty() {
            return Err(
                "no reflection probe names a `captured` file: set one in its inspector".into(),
            );
        }
        Ok(captured
            .iter()
            .map(|probe| {
                format!(
                    "captured the probe at {} -> {}",
                    probe.position,
                    probe.path.display()
                )
            })
            .collect())
    }

    /// A sky by its path under the asset directory (a `*.sky.ron`, or an image), cooked as a
    /// loose load cooks it: what the 360° view and MCP's `sky.preview` show.
    pub fn cooked_sky(&self, relative: &str) -> Result<CookedSky, String> {
        ackee_engine::asset::load_sky(self.asset_root().join(relative)).map_err(|e| e.to_string())
    }
}
