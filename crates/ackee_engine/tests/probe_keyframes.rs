//! Baked light probes that follow the clock: a scene whose volume names hours loads every
//! keyframe, picks the two the time of day falls between, and hands the renderer a different
//! one once the clock crosses the midpoint.
//!
//! The parts that need a GPU skip (and pass with a message) when no adapter is available,
//! unless `ACKEE_REQUIRE_GPU=1` is set; the arithmetic below them does not.

use ackee_engine::game::{LightProbes, clear_scene, load_scene_file};
use ackee_engine::prelude::*;
use ackee_engine::probe_keyframes::{DEFAULT_HOUR, ProbeKeyframes, update_probe_keyframes};
use ackee_engine::render::RenderError;
use ackee_engine::weather::Weather;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A grey floor under a sun the clock turns, with a keyframed probe volume above it. The
/// weather starts at noon with its clock stopped, so nothing moves the time of day but the
/// test.
const LEVEL: &str = r#"(
    environment: (
        bloom_intensity: 0.0,
        weather: Some((time_of_day: 12.0, day_length: 0.0, advance_time: false, latitude: 45.0, date: 172)),
    ),
    entities: [
        (
            transform: (translation: (0.0, 6.0, 0.001), look_at: Some((0.0, 0.0, 0.0))),
            camera: Some(()),
        ),
        (
            transform: (rotation: (-45.0, 0.0, 0.0)),
            directional_light: Some((intensity: 3.0, ambient: (0.02, 0.02, 0.03), shadows: true, sun: true)),
        ),
        (
            transform: (scale: (40.0, 1.0, 40.0)),
            mesh: Some(Plane(uv_repeat: 1.0)),
            material: Some((base_color: (0.8, 0.8, 0.8, 1.0), roughness: 1.0)),
        ),
        (
            name: Some("Day probes"),
            transform: (translation: (0.0, 1.0, 0.0)),
            light_probes: Some((
                size: (4.0, 2.0, 4.0), spacing: 2.0, samples: 64, bounces: 1,
                file: "day.probes", times: [6.0, 12.0, 18.0],
            )),
        ),
    ],
)"#;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee-probe-keyframes-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The baker's copy of the renderer's horizon fade is the renderer's curve.
///
/// `ackee_bake` cannot depend on `ackee_render` (a CPU path tracer has no business pulling in
/// wgpu), so it keeps its own five lines of the same smoothstep. This is the one crate that
/// sees both, and so the only place the copy can be held to the original.
#[test]
fn the_bakers_horizon_fade_is_the_renderers() {
    assert_eq!(
        ackee_bake::HORIZON_FADE_DEGREES,
        ackee_render::HORIZON_FADE_DEGREES,
    );
    for step in -40..=40 {
        let elevation = (step as f32 * 0.25).to_radians();
        // A light shining down from a body at this elevation.
        let forward = Vec3::new(0.0, -elevation.sin(), -elevation.cos());
        assert_eq!(
            ackee_bake::horizon_fade(forward),
            ackee_render::horizon_fade(forward),
            "at {} degrees",
            step as f32 * 0.25,
        );
    }
}

/// And the sun the baker places is the sun the weather turns the light to.
#[test]
fn the_baker_puts_the_sun_where_the_weather_does() {
    for hour in [0.0, 5.5, 12.0, 18.25, 23.75] {
        let time = ackee_bake::SkyTime {
            hour,
            latitude: 52.0,
            date: 355,
        };
        assert_eq!(
            time.sun(),
            ackee_engine::weather::sun_direction(hour, 52.0, 355),
        );
        assert_eq!(
            time.moon(),
            ackee_engine::weather::moon_direction(hour, 52.0, 355),
        );
    }
}

#[test]
fn a_keyframed_volume_loads_every_hour_and_follows_the_clock() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = scratch("clock");
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();

    // Unbaked: the scene loads, warns, and lights nothing.
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &level).unwrap();
    assert!(
        world.resource::<ProbeKeyframes>().is_none(),
        "not baked yet"
    );
    assert!(!world.resource::<Renderer>().unwrap().has_light_probes());
    clear_scene(&mut world);

    let baked = ackee_bake::bake_scene_file(&level).unwrap();
    assert_eq!(baked.len(), 3);
    load_scene_file(&mut world, &level).unwrap();

    let keyframes = world.resource::<ProbeKeyframes>().expect("loaded");
    assert_eq!(keyframes.hours().collect::<Vec<_>>(), [6.0, 12.0, 18.0]);
    // The volume is on the entity, marked as one the file name alone does not find.
    assert!(
        world
            .query_ref::<&LightProbes>()
            .any(|probes| probes.keyframed),
    );
    // The scene opens at noon, which is a keyframe, so the renderer holds that one.
    assert!(world.resource::<Renderer>().unwrap().has_light_probes());
    assert_eq!(keyframes.pushed(), Some(1));

    // Three in the afternoon is halfway from noon to six: still noon's, by a hair.
    let set = |world: &mut World, hours: f32| {
        world.resource_mut::<Weather>().unwrap().time_of_day = hours;
        update_probe_keyframes(world);
    };
    set(&mut world, 14.9);
    assert_eq!(
        world.resource::<ProbeKeyframes>().unwrap().pushed(),
        Some(1)
    );
    // Past the midpoint the renderer is given the evening keyframe, once.
    set(&mut world, 15.1);
    assert_eq!(
        world.resource::<ProbeKeyframes>().unwrap().pushed(),
        Some(2)
    );
    set(&mut world, 17.0);
    assert_eq!(
        world.resource::<ProbeKeyframes>().unwrap().pushed(),
        Some(2)
    );
    // Across midnight: six in the evening holds until half past midnight, then six in the
    // morning takes over.
    set(&mut world, 23.0);
    assert_eq!(
        world.resource::<ProbeKeyframes>().unwrap().pushed(),
        Some(2)
    );
    set(&mut world, 1.0);
    assert_eq!(
        world.resource::<ProbeKeyframes>().unwrap().pushed(),
        Some(0)
    );

    // And the pair-and-weight the renderer will one day take.
    let keyframes = world.resource::<ProbeKeyframes>().unwrap();
    assert_eq!(keyframes.current(0.0), Some((2, 0, 0.5)));
    assert_eq!(keyframes.current(9.0), Some((0, 1, 0.5)));

    clear_scene(&mut world);
    assert!(world.resource::<ProbeKeyframes>().is_none());
    assert!(!world.resource::<Renderer>().unwrap().has_light_probes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_weather_the_clock_stands_at_noon() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = scratch("noon");
    let level = dir.join("level.ron");
    // The same scene with no weather at all: no clock, no sun turned by one.
    let without = LEVEL.replace(
        "        weather: Some((time_of_day: 12.0, day_length: 0.0, advance_time: false, latitude: 45.0, date: 172)),\n",
        "",
    );
    std::fs::write(&level, &without).unwrap();
    assert!(!without.contains("weather"));

    ackee_bake::bake_scene_file(&level).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &level).unwrap();

    assert!(world.resource::<Weather>().is_none(), "no clock");
    let keyframes = world.resource::<ProbeKeyframes>().expect("loaded");
    assert_eq!(
        keyframes.pushed(),
        keyframes.nearest(DEFAULT_HOUR),
        "the keyframe nearest noon",
    );
    assert_eq!(keyframes.pushed(), Some(1));

    let _ = std::fs::remove_dir_all(&dir);
}

/// The pack takes the keyframes, and a scene whose keyframes are not baked does not cook --
/// including when the file the scene *names* is there and the hours are not.
#[test]
fn the_cook_packs_the_keyframes_and_not_the_name() {
    use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};

    let dir = scratch("cook");
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();
    ackee_bake::bake_scene_file(&level).unwrap();

    let options = CookOptions {
        root: dir.clone(),
        scene: Some(level.clone()),
        input: None,
        compress_textures: false,
        cache: None,
        ..Default::default()
    };
    let report = cook_to_file(&options, &dir.join("game.ackpak")).unwrap();
    assert_eq!(report.count(CookKind::LightProbes), 3, "one file per hour");

    // The unkeyframed name is not what the cook asks for: writing it changes nothing, and
    // removing an hour still fails.
    std::fs::write(
        dir.join("day.probes"),
        std::fs::read(dir.join("day.12.00.probes")).unwrap(),
    )
    .unwrap();
    std::fs::remove_file(dir.join("day.06.00.probes")).unwrap();
    let error = cook_to_file(&options, &dir.join("game.ackpak")).unwrap_err();
    assert!(
        error.contains("`day.06.00.probes`, which does not exist"),
        "{error}",
    );

    let _ = std::fs::remove_dir_all(&dir);
}
