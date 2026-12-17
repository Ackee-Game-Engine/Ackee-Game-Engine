//! Blending the render volumes the camera is inside, once a frame.
//!
//! The scene's `environment` is the base; every [`RenderVolume`] containing the camera adds
//! its overrides on top, by priority and by how far inside it the camera is. What comes out
//! is [`ackee_scene::volume::RenderSettings`], which is what the renderer's post settings,
//! sky intensity and probe settings are set from — so a setting is written in one place and
//! read from one place, whether or not the scene has a single volume in it.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{Camera, MaterialParameter, RenderVolume, Renderer};
use ackee_scene::volume::{BlendedVolume, RenderSettings, SettingSources, blend};
use ackee_scene::{GlobalTransform, Name, Transform};

/// This frame's blended settings, and which volume each one came from.
///
/// A setting absent from `sources` came from the scene's `environment`. The editor's Settings
/// panel reads both: the value in force, and why.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActiveRenderSettings {
    pub settings: RenderSettings,
    pub sources: SettingSources,
}

/// Blends the volumes the camera is inside and applies the result to the renderer.
///
/// Runs after the transforms so the camera's world position is this frame's. A world with no
/// renderer still gets the resource, which is what the headless tests read.
pub fn update_render_volumes(world: &mut World) {
    let render_scale = lay_in_graphics(world, startup_graphics());
    let Some(active) = blended_settings(world) else {
        return;
    };
    apply(world, active);
    // After the blend, so the scale lands on the mode the settings just chose: while an
    // upscaler draws, a render scale by name is its scale rather than the one without it.
    if let Some(scale) = render_scale
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        renderer.set_render_scale(scale);
    }
    apply_material_parameter_components(world);
}

/// The environment variable a run is handed graphics settings by name in, before its first
/// frame: `ACKEE_GRAPHICS=anti_aliasing=3,upscaler_quality=1`.
///
/// It is how `ackee parity` holds a renderer mode no scene asks for -- an upscaler above all --
/// to the same byte-for-byte parity as the scenes' own: a row's `graphics` table
/// (`ackee_project::parity::GRAPHICS_ENV`, the same name) reaches every run, dynamic and
/// packaged, in both languages. The settings go where an options menu's choices go, the
/// [`ackee_scene::GraphicsOverrides`] laid over the blend, as if gameplay had set them before
/// the first frame; `render_scale` goes to the renderer, as it does by name. Gameplay that
/// sets one of them afterwards has the last word, as it would over a menu's.
pub const GRAPHICS_ENV: &str = "ACKEE_GRAPHICS";

/// The names [`GRAPHICS_ENV`] takes: the settings by name the blend's last layer knows
/// (`apply_overrides`), and `render_scale` and `dlss_model`, which go to the renderer.
/// `dynamic_gi` is not among them: by name it also switches the voxel clipmap, which only
/// gameplay's own call does.
pub const GRAPHICS_ENV_NAMES: [&str; 17] = [
    "anti_aliasing",
    "upscaler_quality",
    "sharpness",
    "ray_reconstruction",
    "reflections",
    "ray_traced_reflections",
    "reflection_resolution",
    "ambient_occlusion",
    "bloom",
    "tonemapping",
    "exposure",
    "toon",
    "outline",
    "render_scale",
    "dlss_model",
    // The scalability's texture budget (Phase 28i), given to the renderer before the first
    // scene loads (`game::restore_scalability`), since it decides what that scene uploads.
    "texture_budget_mb",
    // How far out terrains keep their finer levels, a scalability setting given to the renderer
    // with the texture budget.
    "terrain_detail",
];

/// The names a project's `[graphics]` has laid over the scene ([`set_project_graphics`]).
#[derive(Debug, Default, Clone, PartialEq)]
struct ProjectGraphics(Vec<String>);

/// Lays a project's graphics switches (`[graphics]` in `ackee.toml`) over every scene, by
/// name: the settings an options menu sets, put where an options menu puts them
/// ([`ackee_scene::GraphicsOverrides`], the blend's last layer).
///
/// Called again it replaces what it laid before, so the editor calls it whenever a switch is
/// changed: a switch handed back to the scenes is taken off the layer. In a game it is called
/// once, before the first frame, and gameplay that sets one of the names afterwards has the
/// last word.
///
/// Dynamic GI by name is more than the blend's flag: the voxel clipmap its probes trace
/// follows it, as it does when gameplay sets it. While the project holds the switch the
/// clipmap follows the blend (in the volumes' `apply` step); handed back, it is the scene's
/// again.
pub fn set_project_graphics(world: &mut World, switches: &[(&str, f32)]) {
    let before = world
        .resource::<ProjectGraphics>()
        .cloned()
        .unwrap_or_default();
    if before.0.is_empty() && switches.is_empty() {
        return;
    }
    if world.resource::<ackee_scene::GraphicsOverrides>().is_none() {
        world.insert_resource(ackee_scene::GraphicsOverrides::default());
    }
    let overrides = world
        .resource_mut::<ackee_scene::GraphicsOverrides>()
        .expect("inserted above");
    for name in &before.0 {
        overrides.0.remove(name);
    }
    for (name, value) in switches {
        overrides.0.insert((*name).to_owned(), *value);
    }
    let holds = |names: &[String]| names.iter().any(|name| name == "dynamic_gi");
    let now = ProjectGraphics(
        switches
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect(),
    );
    if holds(&before.0) && !holds(&now.0) {
        let scene = world
            .resource::<crate::game::SceneEnvironment>()
            .is_some_and(|environment| environment.0.dynamic_gi);
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            let voxels = ackee_render::VoxelSettings {
                enabled: scene,
                ..renderer.voxel_settings()
            };
            renderer.set_voxel_settings(voxels);
        }
    }
    world.insert_resource(now);
    // The blend is worked out again and applied, whether or not it came out different.
    world.remove_resource::<ActiveRenderSettings>();
}

/// Applies the scene's own settings with the graphics settings by name laid over them, and
/// no volume blended in: what an editor shows while nothing is playing.
///
/// A game blends every frame ([`update_render_volumes`]), so its switches reach the renderer
/// with the blend. An editor that is not playing runs no schedule and applies a scene's
/// environment as it is edited, which is the scene alone; this is the same last layer over
/// that, so a project's switches are in force in the view as they are in the game.
pub fn apply_scene_with_overrides(world: &mut World) {
    let Some(base) = world
        .resource::<crate::game::SceneEnvironment>()
        .map(|environment| RenderSettings::from_environment(&environment.0))
    else {
        return;
    };
    let mut settings = base.clone();
    if let Some(overrides) = world.resource::<ackee_scene::GraphicsOverrides>() {
        apply_overrides(&mut settings, &base, overrides);
    }
    world.remove_resource::<ActiveRenderSettings>();
    apply(
        world,
        ActiveRenderSettings {
            settings,
            sources: SettingSources::new(),
        },
    );
}

/// Reads [`GRAPHICS_ENV`]'s `name=value` pairs, comma-separated. An unknown name or a value
/// that is not a number is an error rather than a setting quietly not applied: a parity row
/// that tested nothing would pass.
pub fn parse_graphics_settings(text: &str) -> Result<Vec<(String, f32)>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("`{pair}` is not name=value"))?;
            let name = name.trim();
            if !GRAPHICS_ENV_NAMES.contains(&name) {
                return Err(format!(
                    "`{name}` is not a graphics setting a run can be given; the names are {}",
                    GRAPHICS_ENV_NAMES.join(", ")
                ));
            }
            let value: f32 = value
                .trim()
                .parse()
                .map_err(|_| format!("`{name}` is not a number: `{}`", value.trim()))?;
            if !value.is_finite() {
                return Err(format!("`{name}` is not a finite number"));
            }
            Ok((name.to_owned(), value))
        })
        .collect()
}

/// This process's [`GRAPHICS_ENV`], read once. One that does not parse is an error in the log
/// and none of it is applied; `ackee parity` checks its table before it runs anything, so a
/// row never gets that far.
pub(crate) fn startup_graphics() -> &'static [(String, f32)] {
    static SETTINGS: std::sync::OnceLock<Vec<(String, f32)>> = std::sync::OnceLock::new();
    SETTINGS.get_or_init(|| {
        // `r.graphics` (Phase 85b), whose old name is `GRAPHICS_ENV`.
        let Some(text) = ackee_core::cvar::text_given("r.graphics") else {
            return Vec::new();
        };
        match parse_graphics_settings(&text) {
            Ok(settings) => {
                if !settings.is_empty() {
                    ackee_core::log::info!(settings = %text, "graphics settings from {GRAPHICS_ENV}");
                }
                settings
            }
            Err(error) => {
                ackee_core::log::error!(%error, "{GRAPHICS_ENV} is not applied");
                Vec::new()
            }
        }
    })
}

/// Whether a world has had [`GRAPHICS_ENV`]'s settings laid in. Once per world, on its first
/// frame with a scene: after it they are gameplay's to change, and they outlive a scene load
/// as gameplay's own do.
struct StartupGraphicsApplied;

/// Lays `settings` into the world's [`ackee_scene::GraphicsOverrides`] the first time the
/// world has a scene to blend, leaving any gameplay set first alone; returns the
/// `render_scale` among them for the caller to hand the renderer after the blend. `None` on
/// every later frame. `dlss_model` goes straight to the renderer, as gameplay's does.
fn lay_in_graphics(world: &mut World, settings: &[(String, f32)]) -> Option<f32> {
    if settings.is_empty()
        || world.resource::<StartupGraphicsApplied>().is_some()
        || world.resource::<crate::game::SceneEnvironment>().is_none()
    {
        return None;
    }
    world.insert_resource(StartupGraphicsApplied);
    if world.resource::<ackee_scene::GraphicsOverrides>().is_none() {
        world.insert_resource(ackee_scene::GraphicsOverrides::default());
    }
    let overrides = world
        .resource_mut::<ackee_scene::GraphicsOverrides>()
        .expect("inserted above");
    let mut render_scale = None;
    let mut dlss_model = None;
    for (name, value) in settings {
        match name.as_str() {
            "render_scale" => render_scale = Some(*value),
            "dlss_model" => dlss_model = Some(*value),
            // In force since before the scene loaded (`game::restore_scalability`).
            "texture_budget_mb" | "terrain_detail" => {}
            _ => {
                overrides.0.entry(name.clone()).or_insert(*value);
            }
        }
    }
    if let Some(value) = dlss_model {
        let model = (value >= 0.0 && value.fract() == 0.0)
            .then(|| ackee_render::DlssModel::from_index(value as u32))
            .flatten();
        match (model, world.resource_mut::<Renderer>()) {
            (Some(model), Some(renderer)) => renderer.set_dlss_model(model),
            (None, _) => ackee_core::log::error!(
                value,
                "{GRAPHICS_ENV}: dlss_model is 0 (Auto), 1 (Transformer) or 2 (CNN)"
            ),
            (Some(_), None) => {}
        }
    }
    render_scale
}

/// Every [`MaterialParameter`] component, applied after the volumes.
///
/// Gameplay has the last word on a parameter it drives: a script raising `wetness` while it
/// rains beats a volume that had an opinion about it.
fn apply_material_parameter_components(world: &mut World) {
    if ackee_render::is_headless(world) {
        return;
    }
    let driven: Vec<(String, [f32; 4])> = world
        .query_ref::<&MaterialParameter>()
        .filter(|p| !p.name.is_empty())
        .map(|p| (p.name.clone(), p.value))
        .collect();
    if driven.is_empty() {
        return;
    }
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    for (name, value) in driven {
        renderer.set_material_parameter(&name, value);
    }
}

/// The settings in force, without touching anything: the scene's `environment` blended with
/// the volumes around `viewpoint`.
///
/// `None` for the viewpoint uses the active `Camera` entity, which is what a running game
/// has. The editor has a camera that is not an entity, so it passes its own position and sees
/// what a player standing there would see.
pub fn blended_settings_at(world: &World, viewpoint: Option<Vec3>) -> Option<ActiveRenderSettings> {
    let base = world
        .resource::<crate::game::SceneEnvironment>()
        .map(|e| RenderSettings::from_environment(&e.0))?;
    let Some(camera) = viewpoint.or_else(|| camera_position(world)) else {
        // No camera, nothing to be inside of: the scene's own settings stand.
        return Some(ActiveRenderSettings {
            settings: base,
            sources: SettingSources::new(),
        });
    };
    let volumes: Vec<BlendedVolume> = world
        .query_ref::<(
            &Transform,
            Option<&GlobalTransform>,
            Option<&Name>,
            &RenderVolume,
        )>()
        .map(|(transform, global, name, volume)| {
            let world_transform = global.map_or(*transform, |g| g.0);
            // The weight is measured in the volume's own space, so a rotated or scaled box is
            // the box it looks like in the editor.
            let local = world_transform.matrix().inverse().transform_point3(camera);
            BlendedVolume {
                profile: volume.profile.clone(),
                weight: volume.shape.weight(local.to_array(), volume.blend),
                priority: volume.priority,
                source: name.map_or_else(|| "Render volume".to_owned(), |n| n.0.clone()),
            }
        })
        .collect();
    let (mut settings, mut sources) = blend(&base, &volumes);
    // The weather goes on top of the volumes rather than among them. A volume says what it is
    // like *here*; the weather says what it is like *now*, and now applies inside the tunnel
    // as much as outside it -- so a storm darkens the exposure the interior volume chose
    // rather than losing to it on priority. It is the same blend either way: the preset being
    // left is laid down whole and the one arriving is mixed in by how far its transition has
    // come, which is a straight crossfade between the two looks.
    if let Some(weather) = world.resource::<crate::weather::Weather>() {
        let presets = weather.profile_volumes();
        if !presets.is_empty() {
            let (blended, weather_sources) = blend(&settings, &presets);
            settings = blended;
            sources.extend(weather_sources);
        }
        // Then the weather's own fog, *added* to whatever fog the scene, the volumes and the
        // preset's look left in force. The field is the eased one, so a fog rolling in thickens
        // over its transition rather than switching at the half-way mark the way a profile's
        // whole `fog` does. It is a density and nothing else: the height, falloff, colour and
        // anisotropy are that fog's -- the scene's section, or its defaults where it has none,
        // or a preset's `fog` once that has taken over. Zero adds nothing, so a scene whose
        // weather has no fog of its own is the frame it drew before this was read.
        let fog = weather.fog_density();
        if fog > 0.0 && fog.is_finite() {
            settings.fog.density += fog;
            sources.insert("fog_density", "Weather".to_owned());
        }
        // And the sky flash, last of all and as a multiplier rather than a value. A bolt has
        // to be brighter than whatever the storm preset had already pulled the sky down to,
        // not brighter than a clear noon, and it lasts two ticks -- so it multiplies the
        // settled value instead of joining the crossfade as a third look.
        if let Some(flash) = weather.flash() {
            settings.sky_intensity *=
                1.0 + crate::weather::FLASH_SKY_GAIN * flash.strength.clamp(0.0, 1.0);
        }
    }
    if let Some(overrides) = world.resource::<ackee_scene::GraphicsOverrides>() {
        apply_overrides(&mut settings, &base, overrides);
        // Named as where those settings came from, as a volume is: the answer to "why are
        // reflections on when the scene says off".
        for name in overrides.0.keys() {
            if let Some(setting) = overridden_setting(name) {
                sources.insert(setting, GRAPHICS_SOURCE.to_owned());
            }
        }
    }
    Some(ActiveRenderSettings { settings, sources })
}

/// What [`ActiveRenderSettings::sources`] names a setting by when the graphics settings by
/// name set it: a project's `[graphics]` switches, or a game's options menu.
pub const GRAPHICS_SOURCE: &str = "Graphics settings";

/// The setting a graphics setting by name lays over, as the sources name it.
fn overridden_setting(name: &str) -> Option<&'static str> {
    Some(match name {
        "dynamic_gi" => "dynamic_gi",
        "reflections" | "ray_traced_reflections" | "reflection_resolution" => "reflections",
        "ambient_occlusion" => "ambient_occlusion",
        "toon" => "toon",
        "outline" => "outline",
        "bloom" => "bloom_intensity",
        "motion_blur" => "motion_blur",
        "tonemapping" => "tonemapping",
        "anti_aliasing" => "anti_aliasing",
        "upscaler_quality" => "upscaler_quality",
        "sharpness" => "sharpness",
        "exposure" => "exposure",
        _ => return None,
    })
}

/// Lays gameplay's graphics settings over the blend: the player's options have the last word.
///
/// A switch that turns something back on takes the blend's own settings for it, then the
/// scene's, then the defaults, so turning reflections off and on again gives back the
/// reflections the scene was set up with rather than the engine's.
fn apply_overrides(
    settings: &mut RenderSettings,
    base: &RenderSettings,
    overrides: &ackee_scene::GraphicsOverrides,
) {
    use ackee_scene::format::{
        AntiAliasingDesc, ReflectionModeDesc, ReflectionResolutionDesc, UpscalerQualityDesc,
    };
    for (name, value) in &overrides.0 {
        let (value, on) = (*value, *value != 0.0);
        match name.as_str() {
            "dynamic_gi" => settings.dynamic_gi = on,
            "reflections" => {
                settings.reflections = on.then(|| {
                    settings
                        .reflections
                        .or(base.reflections)
                        .unwrap_or_default()
                });
            }
            "ambient_occlusion" => {
                settings.ambient_occlusion = on.then(|| {
                    settings
                        .ambient_occlusion
                        .or(base.ambient_occlusion)
                        .unwrap_or_default()
                });
            }
            // Toon shading and outlines, the player's switch over the scene's look: back on is
            // the blend's own settings, then the scene's, then the defaults.
            "toon" => {
                settings.toon = on.then(|| settings.toon.or(base.toon).unwrap_or_default());
            }
            "outline" => {
                settings.outline =
                    on.then(|| settings.outline.or(base.outline).unwrap_or_default());
            }
            "bloom" => settings.bloom_intensity = value.max(0.0),
            // A strength on the blend's own shutter, then the scene's, then the default one:
            // 0 is off, 1 as set up, and a stronger one stops at a full shutter.
            "motion_blur" => {
                settings.motion_blur = on.then(|| {
                    let blur = settings
                        .motion_blur
                        .or(base.motion_blur)
                        .unwrap_or_default();
                    ackee_scene::format::MotionBlurDesc {
                        shutter: (blur.shutter * value).clamp(0.0, 1.0),
                        ..blur
                    }
                });
            }
            "tonemapping" => settings.tonemapping = on,
            "anti_aliasing" => {
                settings.anti_aliasing = match value as i32 {
                    0 => AntiAliasingDesc::None,
                    1 => AntiAliasingDesc::Fxaa,
                    3 => AntiAliasingDesc::Fsr,
                    4 => AntiAliasingDesc::Dlss,
                    _ => AntiAliasingDesc::Taa,
                };
            }
            "upscaler_quality" => {
                settings.upscaler_quality = match value as i32 {
                    0 => UpscalerQualityDesc::Native,
                    2 => UpscalerQualityDesc::Balanced,
                    3 => UpscalerQualityDesc::Performance,
                    4 => UpscalerQualityDesc::UltraPerformance,
                    _ => UpscalerQualityDesc::Quality,
                };
            }
            "sharpness" => settings.sharpness = value.clamp(0.0, 1.0),
            "ray_reconstruction" => settings.ray_reconstruction = on,
            "exposure" => {
                settings.exposure = value.max(0.0);
                settings.exposure_mode = None;
            }
            _ => {}
        }
    }
    // After the switch, whatever order the names sort in: these only say how.
    if let Some(reflections) = settings.reflections.as_mut() {
        if let Some(traced) = overrides.0.get("ray_traced_reflections") {
            reflections.mode = if *traced != 0.0 {
                ReflectionModeDesc::RayTraced
            } else {
                ReflectionModeDesc::ScreenSpace
            };
        }
        if let Some(full) = overrides.0.get("reflection_resolution") {
            reflections.resolution = if *full != 0.0 {
                ReflectionResolutionDesc::Full
            } else {
                ReflectionResolutionDesc::Half
            };
        }
    }
}

/// [`blended_settings_at`] from the active camera.
pub fn blended_settings(world: &World) -> Option<ActiveRenderSettings> {
    blended_settings_at(world, None)
}

/// The active 3D camera's world position.
fn camera_position(world: &World) -> Option<Vec3> {
    world
        .query_ref::<(&Transform, Option<&GlobalTransform>, &Camera)>()
        .find(|(.., camera)| camera.active)
        .map(|(transform, global, _)| global.map_or(*transform, |g| g.0).translation)
}

/// Stores the settings and pushes the parts of them the renderer holds.
fn apply(world: &mut World, active: ActiveRenderSettings) {
    if world
        .resource::<ActiveRenderSettings>()
        .is_some_and(|current| *current == active)
    {
        return;
    }
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    let grade = Some(crate::game::grading_from(&active.settings.grading, &root));
    let world_sky_controls = world
        .resource::<crate::sky::SkyControls>()
        .copied()
        .unwrap_or_default();
    // A profile that names a sky blends to it (Phase 50d).
    crate::sky::follow_profile(world, active.settings.sky.as_deref());
    let project_gi = world
        .resource::<ProjectGraphics>()
        .is_some_and(|project| project.0.iter().any(|name| name == "dynamic_gi"));
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        let settings = &active.settings;
        let post = crate::game::post_settings_from(settings);
        if renderer.post_settings() != post {
            renderer.set_post_settings(post);
        }
        let controls = world_sky_controls;
        renderer.set_environment_intensity(settings.sky_intensity * controls.intensity_scale());
        renderer.set_image_sky_weight(settings.image_sky_weight);
        renderer.set_shadow_settings(crate::game::shadow_settings_from(&settings.shadows));
        renderer.set_fog(crate::game::fog_from(&settings.fog));
        renderer.set_toon(settings.toon.as_ref().map(toon_from));
        renderer.set_outline(settings.outline.as_ref().map(outline_from));
        let probes = ackee_render::ProbeSettings {
            enabled: settings.dynamic_gi,
            ..renderer.probe_settings()
        };
        if renderer.probe_settings() != probes {
            renderer.set_probe_settings(probes);
        }
        // The clipmap the probes trace, while the project holds the switch
        // ([`set_project_graphics`]); otherwise it is the scene's, set as the scene loads.
        if project_gi && renderer.caps().tier == ackee_render::Tier::Full {
            let voxels = ackee_render::VoxelSettings {
                enabled: settings.dynamic_gi,
                ..renderer.voxel_settings()
            };
            if renderer.voxel_settings() != voxels {
                renderer.set_voxel_settings(voxels);
            }
        }
        for (name, value) in &settings.parameters {
            renderer.set_material_parameter(name, *value);
        }
        // The grade's own lookup table is loaded where the asset root is known, so the
        // renderer keeps the one it has unless the volumes asked for a different grade.
        if grade.as_ref() != Some(renderer.grading())
            && let Some(grade) = grade
        {
            renderer.set_grading(grade);
        }
    }
    world.insert_resource(active);
}

/// The scene's toon shading, as the renderer takes it.
pub(crate) fn toon_from(toon: &ackee_scene::format::ToonDesc) -> ackee_render::ToonSettings {
    ackee_render::ToonSettings {
        bands: toon.bands,
        softness: toon.softness,
        shadow_tint: toon.shadow_tint,
        shadow_floor: toon.shadow_floor,
        rim: toon.rim,
        rim_color: toon.rim_color,
        specular: toon.specular,
        specular_size: toon.specular_size,
    }
}

/// The scene's outlines, as the renderer takes them.
pub(crate) fn outline_from(
    outline: &ackee_scene::format::OutlineDesc,
) -> ackee_render::OutlineSettings {
    ackee_render::OutlineSettings {
        thickness: outline.thickness,
        color: outline.color,
        depth_threshold: outline.depth_threshold,
        normal_threshold: outline.normal_threshold,
        fade_start: outline.fade_start,
        fade_end: outline.fade_end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_settings_parse_from_their_environment_variable() {
        assert_eq!(
            parse_graphics_settings("anti_aliasing=3, upscaler_quality=1,render_scale=0.5,")
                .unwrap(),
            [
                ("anti_aliasing".to_owned(), 3.0),
                ("upscaler_quality".to_owned(), 1.0),
                ("render_scale".to_owned(), 0.5),
            ]
        );
        assert!(parse_graphics_settings("").unwrap().is_empty());
        let error = |text| parse_graphics_settings(text).unwrap_err();
        assert!(error("anti_aliasing").contains("not name=value"));
        assert!(error("antialiasing=3").contains("not a graphics setting"));
        assert!(error("dynamic_gi=1").contains("not a graphics setting"));
        assert!(error("sharpness=soft").contains("not a number"));
        assert!(error("sharpness=NaN").contains("not a finite number"));
    }

    /// The settings go in once, on the first frame with a scene, as gameplay's overrides --
    /// under any gameplay set first -- and `render_scale` comes back for the renderer.
    #[test]
    fn graphics_settings_are_laid_in_once_under_gameplays() {
        let settings =
            parse_graphics_settings("anti_aliasing=3,sharpness=0.5,render_scale=0.75").unwrap();
        let mut world = World::new();
        assert_eq!(
            lay_in_graphics(&mut world, &settings),
            None,
            "nothing before there is a scene"
        );
        world.insert_resource(crate::game::SceneEnvironment(Default::default()));
        let mut gameplay = ackee_scene::GraphicsOverrides::default();
        gameplay.0.insert("sharpness".into(), 0.2);
        world.insert_resource(gameplay);
        assert_eq!(lay_in_graphics(&mut world, &settings), Some(0.75));
        let overrides = &world
            .resource::<ackee_scene::GraphicsOverrides>()
            .unwrap()
            .0;
        assert_eq!(overrides["anti_aliasing"], 3.0);
        assert_eq!(overrides["sharpness"], 0.2, "gameplay's own is kept");
        assert!(!overrides.contains_key("render_scale"));

        world
            .resource_mut::<ackee_scene::GraphicsOverrides>()
            .unwrap()
            .0
            .insert("anti_aliasing".into(), 2.0);
        assert_eq!(lay_in_graphics(&mut world, &settings), None, "only once");
        assert_eq!(
            world
                .resource::<ackee_scene::GraphicsOverrides>()
                .unwrap()
                .0["anti_aliasing"],
            2.0,
            "and afterwards gameplay has the last word"
        );
    }
}
