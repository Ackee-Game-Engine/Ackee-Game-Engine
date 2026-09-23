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
    let Some(active) = blended_settings(world) else {
        return;
    };
    apply(world, active);
    apply_material_parameter_components(world);
}

/// Every [`MaterialParameter`] component, applied after the volumes.
///
/// Gameplay has the last word on a parameter it drives: a script raising `wetness` while it
/// rains beats a volume that had an opinion about it.
fn apply_material_parameter_components(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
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
    }
    Some(ActiveRenderSettings { settings, sources })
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
            "bloom" => settings.bloom_intensity = value.max(0.0),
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
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        let settings = &active.settings;
        let post = crate::game::post_settings_from(settings);
        if renderer.post_settings() != post {
            renderer.set_post_settings(post);
        }
        renderer.set_environment_intensity(settings.sky_intensity);
        renderer.set_shadow_settings(crate::game::shadow_settings_from(&settings.shadows));
        renderer.set_fog(crate::game::fog_from(&settings.fog));
        let probes = ackee_render::ProbeSettings {
            enabled: settings.dynamic_gi,
            ..renderer.probe_settings()
        };
        if renderer.probe_settings() != probes {
            renderer.set_probe_settings(probes);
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
