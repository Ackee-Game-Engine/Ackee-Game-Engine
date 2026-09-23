//! Render volumes: the settings in force are the scene's, blended with the volumes the camera
//! is inside.
//!
//! No GPU here — the blend runs on a headless world, and what it produces is a resource. The
//! renderer only ever receives what this resource says.

use ackee_engine::game::{clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render_volumes::ActiveRenderSettings;
use ackee_engine::scene::format::SceneFile;
use std::path::Path;

fn world_with(scene: &str) -> World {
    let mut world = World::new();
    clear_scene(&mut world);
    let file = SceneFile::parse(scene, Path::new("volumes.ron")).expect("the scene parses");
    spawn_scene(&mut world, &file, Path::new(".")).expect("the scene spawns");
    world
}

/// Runs the post-update blend by hand, as a frame would.
fn settings(world: &mut World) -> ActiveRenderSettings {
    ackee_engine::scene::hierarchy::propagate_transforms(world);
    ackee_engine::render_volumes::update_render_volumes(world);
    world
        .resource::<ActiveRenderSettings>()
        .cloned()
        .expect("the blend always leaves one")
}

/// A camera at `z`, and an interior volume four meters wide at the origin.
fn scene_with_volume(z: f32) -> String {
    format!(
        r#"(
    environment: (exposure: 1.0),
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: (0.0, 0.0, {z})),
            camera: Some(()),
        ),
        (
            name: Some("Interior"),
            render_volume: Some((
                overrides: (exposure: Some(0.25)),
                shape: Box(size: (4.0, 4.0, 4.0)),
                blend: 1.0,
            )),
        ),
    ],
)"#
    )
}

#[test]
fn a_scene_without_volumes_is_its_environment() {
    let mut world = world_with(
        r#"(
    environment: (exposure: 2.5, bloom_intensity: 0.75),
    entities: [(camera: Some(()))],
)"#,
    );
    let active = settings(&mut world);
    assert_eq!(active.settings.exposure, 2.5);
    assert_eq!(active.settings.bloom_intensity, 0.75);
    assert!(active.sources.is_empty(), "no volume touched anything");
}

#[test]
fn a_volume_blends_in_as_the_camera_enters_it() {
    // Outside the box: the scene's own exposure.
    let mut world = world_with(&scene_with_volume(4.0));
    assert_eq!(settings(&mut world).settings.exposure, 1.0);

    // On the face: the blend has not started.
    let mut world = world_with(&scene_with_volume(2.0));
    assert_eq!(settings(&mut world).settings.exposure, 1.0);

    // Half a meter inside a one-meter blend distance: half way to 0.25.
    let mut world = world_with(&scene_with_volume(1.5));
    let active = settings(&mut world);
    assert!(
        (active.settings.exposure - 0.625).abs() < 1e-6,
        "half way from 1.0 to 0.25, got {}",
        active.settings.exposure
    );
    assert_eq!(
        active.sources["exposure"], "Interior",
        "and the panel says so"
    );

    // Well inside: the volume's own.
    let mut world = world_with(&scene_with_volume(0.0));
    assert_eq!(settings(&mut world).settings.exposure, 0.25);
}

#[test]
fn a_volume_follows_the_entity_it_is_on() {
    // The same box, moved ten meters down -Z, with the camera at the origin: outside.
    let scene = r#"(
    environment: (exposure: 1.0),
    entities: [
        (camera: Some(())),
        (
            name: Some("Interior"),
            transform: (translation: (0.0, 0.0, -10.0)),
            render_volume: Some((
                overrides: (exposure: Some(0.25)),
                shape: Box(size: (4.0, 4.0, 4.0)),
            )),
        ),
    ],
)"#;
    let mut world = world_with(scene);
    assert_eq!(settings(&mut world).settings.exposure, 1.0);
}

#[test]
fn a_global_volume_applies_wherever_the_camera_is() {
    let scene = r#"(
    environment: (exposure: 1.0),
    entities: [
        (transform: (translation: (0.0, 0.0, 1000.0)), camera: Some(())),
        (
            name: Some("Look"),
            render_volume: Some((overrides: (exposure: Some(4.0)), shape: Global)),
        ),
    ],
)"#;
    let mut world = world_with(scene);
    let active = settings(&mut world);
    assert_eq!(active.settings.exposure, 4.0);
    assert_eq!(active.sources["exposure"], "Look");
}

#[test]
fn priority_decides_where_volumes_overlap() {
    let scene = r#"(
    environment: (exposure: 1.0),
    entities: [
        (camera: Some(())),
        (
            name: Some("Outer"),
            render_volume: Some((overrides: (exposure: Some(2.0)), priority: 0)),
        ),
        (
            name: Some("Inner"),
            render_volume: Some((overrides: (exposure: Some(8.0)), priority: 5)),
        ),
    ],
)"#;
    let mut world = world_with(scene);
    let active = settings(&mut world);
    assert_eq!(active.settings.exposure, 8.0);
    assert_eq!(active.sources["exposure"], "Inner");
}

#[test]
fn a_volume_blends_the_global_material_parameters_it_names() {
    // Two parameters in the scene; the volume moves one and says nothing about the other.
    let scene = |z: f32| {
        format!(
            r#"(
    environment: (parameters: {{"wetness": (0.0, 0.0, 0.0, 0.0), "dust": (1.0, 1.0, 1.0, 1.0)}}),
    entities: [
        (transform: (translation: (0.0, 0.0, {z})), camera: Some(())),
        (
            name: Some("Rain"),
            render_volume: Some((
                overrides: (parameters: {{"wetness": (1.0, 1.0, 1.0, 1.0)}}),
                shape: Box(size: (4.0, 4.0, 4.0)),
                blend: 1.0,
            )),
        ),
    ],
)"#
        )
    };

    let mut world = world_with(&scene(4.0));
    let outside = settings(&mut world).settings.parameters;
    assert_eq!(outside["wetness"], [0.0; 4], "outside, the scene's value");
    assert_eq!(outside["dust"], [1.0; 4]);

    let mut world = world_with(&scene(1.5));
    let half = settings(&mut world).settings.parameters;
    assert_eq!(half["wetness"], [0.5; 4], "half way across the blend");
    assert_eq!(half["dust"], [1.0; 4], "the volume said nothing about it");

    let mut world = world_with(&scene(0.0));
    let active = settings(&mut world);
    assert_eq!(active.settings.parameters["wetness"], [1.0; 4]);
    assert_eq!(active.sources["parameters"], "Rain");
}

/// What gameplay sets with `set_graphics` is the blend's last layer: over the scene and over
/// any volume, in the frame it is set, and still there after a load brings the scene back.
#[test]
fn gameplay_overrides_have_the_last_word() {
    use ackee_engine::scene::GraphicsOverrides;

    // Deep inside the volume, which says 0.25.
    let mut world = world_with(&scene_with_volume(0.0));
    assert_eq!(settings(&mut world).settings.exposure, 0.25);
    let mut overrides = GraphicsOverrides::default();
    overrides.0.insert("exposure".into(), 1.5);
    overrides.0.insert("dynamic_gi".into(), 0.0);
    world.insert_resource(overrides);
    let active = settings(&mut world);
    assert_eq!(active.settings.exposure, 1.5);
    assert!(!active.settings.dynamic_gi);

    // A load puts the scene's environment back; the player's options stay on top of it.
    let file = SceneFile::parse(&scene_with_volume(9.0), Path::new("volumes.ron")).unwrap();
    clear_scene(&mut world);
    spawn_scene(&mut world, &file, Path::new(".")).unwrap();
    assert_eq!(settings(&mut world).settings.exposure, 1.5);
}

/// Turning reflections off and on again gives back the scene's reflections, not the engine's
/// defaults, and how they are traced is the player's to say.
#[test]
fn reflections_switched_back_on_are_the_scenes_own() {
    use ackee_engine::scene::GraphicsOverrides;
    use ackee_engine::scene::format::{ReflectionModeDesc, ReflectionResolutionDesc};

    let mut world = world_with(
        r#"(
    environment: (reflections: Some((mode: Auto, resolution: Half, distance: 42.0, max_roughness: 0.3))),
    entities: [(camera: Some(()))],
)"#,
    );
    let mut overrides = GraphicsOverrides::default();
    overrides.0.insert("reflections".into(), 0.0);
    world.insert_resource(overrides);
    assert_eq!(settings(&mut world).settings.reflections, None);

    let overrides = world.resource_mut::<GraphicsOverrides>().unwrap();
    overrides.0.insert("reflections".into(), 1.0);
    overrides.0.insert("ray_traced_reflections".into(), 0.0);
    overrides.0.insert("reflection_resolution".into(), 1.0);
    let reflections = settings(&mut world)
        .settings
        .reflections
        .expect("switched back on");
    assert_eq!(reflections.distance, 42.0);
    assert_eq!(reflections.max_roughness, 0.3);
    assert_eq!(reflections.mode, ReflectionModeDesc::ScreenSpace);
    assert_eq!(reflections.resolution, ReflectionResolutionDesc::Full);
}

/// The upscaler by name: `anti_aliasing` 3 and 4 are FSR and DLSS, and the quality and the
/// sharpness are laid over the blend like it, over what the scene said.
#[test]
fn the_upscaler_is_a_graphics_override() {
    use ackee_engine::scene::GraphicsOverrides;
    use ackee_engine::scene::format::{AntiAliasingDesc, UpscalerQualityDesc};

    let mut world = world_with(
        r#"(
    environment: (anti_aliasing: Taa, upscaler_quality: Native, sharpness: 0.1),
    entities: [(camera: Some(()))],
)"#,
    );
    let active = settings(&mut world);
    assert_eq!(active.settings.anti_aliasing, AntiAliasingDesc::Taa);
    assert_eq!(
        active.settings.upscaler_quality,
        UpscalerQualityDesc::Native
    );
    assert_eq!(active.settings.sharpness, 0.1);

    let mut overrides = GraphicsOverrides::default();
    overrides.0.insert("anti_aliasing".into(), 4.0);
    overrides.0.insert("upscaler_quality".into(), 4.0);
    overrides.0.insert("sharpness".into(), 0.6);
    world.insert_resource(overrides);
    let active = settings(&mut world);
    assert_eq!(active.settings.anti_aliasing, AntiAliasingDesc::Dlss);
    assert_eq!(
        active.settings.upscaler_quality,
        UpscalerQualityDesc::UltraPerformance
    );
    assert_eq!(active.settings.sharpness, 0.6);

    let overrides = world.resource_mut::<GraphicsOverrides>().unwrap();
    overrides.0.insert("anti_aliasing".into(), 3.0);
    overrides.0.insert("upscaler_quality".into(), 2.0);
    let active = settings(&mut world);
    assert_eq!(active.settings.anti_aliasing, AntiAliasingDesc::Fsr);
    assert_eq!(
        active.settings.upscaler_quality,
        UpscalerQualityDesc::Balanced
    );
}
