//! The weather in a running world: the state advancing on the fixed step, the sun and moon
//! turned by the clock, a save that round-trips a storm, and a scene with no weather that is
//! still the scene it was before there was any.
//!
//! All of it headless. The weather is simulation -- ten thousand ticks of arithmetic and two
//! seeded streams -- and there is nothing here a GPU would decide.

use std::path::{Path, PathBuf};

use ackee_engine::core::FixedTime;
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameReport, add_game_systems, capture_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::weather::{Weather, WeatherField};
use ackee_engine::{Schedule, Stage};

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

/// A scratch asset directory with the engine's own weather presets copied in, so the tests
/// find `storm` by the first rule the loader tries rather than by its walk up the tree.
fn scratch(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/weather")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content/weather")).unwrap();
    for preset in ["clear", "overcast", "drizzle", "storm", "blizzard", "fog"] {
        let file = format!("{preset}.weather.ron");
        std::fs::copy(
            repository.join("content/weather").join(&file),
            dir.join("content/weather").join(&file),
        )
        .unwrap();
    }
    dir
}

fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

/// A world stepped by the engine's own fixed stage, which is what puts the weather system on
/// the worker pool with the declaration it registered.
fn schedule() -> Schedule {
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);
    schedule
}

fn fixed_step(schedule: &mut Schedule, world: &mut World) {
    world
        .resource_mut::<FixedTime>()
        .expect("a fixed clock")
        .begin_step();
    schedule.run_stage(Stage::FixedUpdate, world);
}

/// A scene in a storm, with the clock running fast enough that ten thousand ticks cross a
/// sunrise.
const STORM: &str = r#"(
    environment: (
        seed: 7,
        weather: Some((
            time_of_day: 3.0,
            day_length: 240.0,
            advance_time: true,
            latitude: 52.0,
            date: 200,
            preset: Some("storm"),
        )),
    ),
    entities: [
        (name: Some("Sun"), directional_light: Some((sun: true))),
        (name: Some("Moon"), directional_light: Some((moon: true, intensity: 0.05, shadows: false))),
    ],
)"#;

/// The same scene with nothing said about weather: every scene written before Phase 21.
const NO_WEATHER: &str = r#"(
    environment: (seed: 7),
    entities: [(name: Some("Sun"), directional_light: Some(()))],
)"#;

/// The hash after ten thousand ticks, which is the number two runs have to agree on.
fn storm_hash() -> u64 {
    let dir = scratch("determinism");
    let mut world = world_with(&dir, STORM);
    let mut schedule = schedule();
    for _ in 0..10_000 {
        fixed_step(&mut schedule, &mut world);
    }
    let weather = world.resource::<Weather>().expect("the scene has weather");
    assert_eq!(weather.tick(), 10_000);
    weather.hash()
}

#[test]
fn the_state_after_ten_thousand_ticks_hashes_the_same_across_runs_and_thread_counts() {
    let first = storm_hash();
    assert_eq!(first, storm_hash(), "twice in one process");

    // And again in a process with a different worker count. `ackee_core::tasks` reads
    // `ACKEE_THREADS` once per process, so this re-runs the test binary rather than setting
    // the variable here, which is how the hair, cloth and graph determinism tests do it.
    if std::env::var_os("ACKEE_WEATHER_CHILD").is_some() {
        println!("WEATHER {first}");
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "the_state_after_ten_thousand_ticks_hashes_the_same_across_runs_and_thread_counts",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_WEATHER_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("WEATHER "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("WEATHER ").trim(),
            first.to_string(),
            "with ACKEE_THREADS={threads}\n{text}"
        );
    }
}

/// The whole reason the state is worth hashing: a storm that did nothing would hash the same
/// however broken it was.
#[test]
fn a_storm_moves_the_wind_and_strikes_lightning() {
    let dir = scratch("storm");
    let mut world = world_with(&dir, STORM);
    let mut schedule = schedule();
    let mut strikes = 0;
    let mut gusted = false;
    let mut hashes = std::collections::BTreeSet::new();
    for _ in 0..3_600 {
        fixed_step(&mut schedule, &mut world);
        let weather = world.resource::<Weather>().expect("weather");
        strikes += weather.strikes.len();
        gusted |= weather.gust() > 0.5;
        hashes.insert(weather.hash());
    }
    assert!(
        (4..=12).contains(&strikes),
        "a minute of six strikes a minute: {strikes}"
    );
    assert!(gusted, "and the wind gusts");
    assert_eq!(hashes.len(), 3_600, "every tick has a state of its own");
    let weather = world.resource::<Weather>().expect("weather");
    assert_eq!(
        weather.wind_speed(),
        22.0,
        "the preset was snapped in at load"
    );
    assert_eq!(weather.lightning_rate(), 6.0);
    // The wind reached the resource every soft body reads.
    let wind = ackee_engine::simulation::wind(&world);
    assert!(wind.length() >= 22.0, "including the gust: {wind:?}");
}

/// The one number the solar model can be held to exactly.
#[test]
fn solar_elevation_at_noon_on_the_equinox_is_ninety_degrees_minus_the_latitude() {
    let dir = scratch("solar");
    for latitude in [0.0f32, 30.0, 60.0] {
        let scene = format!(
            r#"(
                environment: (weather: Some((time_of_day: 12.0, date: 80, latitude: {latitude}))),
                entities: [(name: Some("Sun"), directional_light: Some((sun: true)))],
            )"#
        );
        let mut world = world_with(&dir, &scene);
        ackee_engine::weather::update_sun_and_moon(&mut world);
        // Read it off the light rather than off the model: what the test is about is that the
        // sun the renderer sees is the sun the clock computed.
        let (transform, _) = world
            .query_ref::<(&Transform, &ackee_engine::render::DirectionalLight)>()
            .find(|(_, light)| light.sun)
            .expect("a sun");
        let elevation = (-transform.forward().y)
            .clamp(-1.0, 1.0)
            .asin()
            .to_degrees();
        assert!(
            (elevation - (90.0 - latitude)).abs() < 0.1,
            "at {latitude} degrees the sun should reach {} degrees, not {elevation}",
            90.0 - latitude
        );
    }
}

/// A light that is neither the sun nor the moon is left exactly where the scene put it, which
/// is what every scene written before the flags relies on.
#[test]
fn an_unflagged_light_is_not_turned() {
    let dir = scratch("unflagged");
    let mut world = world_with(
        &dir,
        r#"(
            environment: (weather: Some((time_of_day: 6.0))),
            entities: [(name: Some("Key"), directional_light: Some(()))],
        )"#,
    );
    ackee_engine::weather::update_sun_and_moon(&mut world);
    let (transform, _) = world
        .query_ref::<(&Transform, &ackee_engine::render::DirectionalLight)>()
        .next()
        .expect("a light");
    assert_eq!(transform.rotation, ackee_engine::core::math::Quat::IDENTITY);
}

/// Below the horizon the light contributes nothing, which is the renderer's half of the deal.
#[test]
fn a_sun_below_the_horizon_is_faded_out() {
    use ackee_engine::render::horizon_fade;
    assert_eq!(
        horizon_fade(Vec3::Y),
        0.0,
        "shining up is the sun having set"
    );
    assert_eq!(horizon_fade(Vec3::NEG_Y), 1.0, "and straight down is noon");
    let just_below = ackee_engine::weather::sun_direction(5.0, 52.0, 355);
    assert!(just_below.y < 0.0, "a winter dawn at 5am is before sunrise");
    assert_eq!(horizon_fade(-just_below), 0.0);
}

/// Save, load, and the storm is the storm it was -- including what was still in flight.
#[test]
fn a_save_round_trips_the_state() {
    let dir = scratch("save");
    let mut world = world_with(&dir, STORM);
    let mut schedule = schedule();
    for _ in 0..600 {
        fixed_step(&mut schedule, &mut world);
    }
    // Something still moving when the save is taken, which is the case a plain scalar state
    // would lose.
    world
        .resource_mut::<Weather>()
        .expect("weather")
        .set_target(WeatherField::CloudCover, 0.1, 120.0);
    for _ in 0..600 {
        fixed_step(&mut schedule, &mut world);
    }
    let before = world.resource::<Weather>().expect("weather").clone();
    assert!(
        before.transition(WeatherField::CloudCover).moving(),
        "the clearing is still under way"
    );

    // A save is a scene file, written and read back the way the engine writes and reads one.
    let saved = capture_scene(&world).to_ron();
    let file = SceneFile::parse(&saved, &dir.join("save.ron")).unwrap();
    let mut loaded = World::new();
    loaded.insert_resource(FixedTime::default());
    spawn_scene(&mut loaded, &file, &dir).unwrap();
    let after = loaded.resource::<Weather>().expect("weather in the save");

    assert_eq!(after.time_of_day, before.time_of_day);
    assert_eq!(after.date, before.date);
    assert_eq!(after.latitude, before.latitude);
    assert_eq!(after.day_length, before.day_length);
    assert_eq!(after.advance_time, before.advance_time);
    assert_eq!(after.precipitation_kind, before.precipitation_kind);
    for field in ackee_engine::weather::WEATHER_FIELDS {
        assert_eq!(
            after.transition(field),
            before.transition(field),
            "{field:?} did not survive the save"
        );
    }
    // And carrying on from the load gets to the same place as carrying on from the state: the
    // clearing goes on clearing rather than restarting or arriving.
    let mut carried = before;
    let mut loaded = loaded;
    for _ in 0..600 {
        let tick = carried.tick() + 1;
        carried.advance(STEP, tick, Vec3::ZERO);
        fixed_step(&mut schedule, &mut loaded);
    }
    assert_eq!(
        loaded.resource::<Weather>().expect("weather").cloud_cover(),
        carried.cloud_cover(),
    );
}

/// The compatibility promise, checked rather than asserted in a comment.
#[test]
fn a_scene_without_weather_has_no_weather_in_its_report() {
    let dir = scratch("none");
    let world = world_with(&dir, NO_WEATHER);
    assert!(world.resource::<Weather>().is_none(), "and no resource");
    let report = GameReport::capture(&world);
    assert_eq!(report.weather, None);
    let json = report.to_json();
    assert!(!json.contains("weather"), "{json}");

    // While a scene that has weather says so, so the absence above means something.
    let stormy = world_with(&dir, STORM);
    let report = GameReport::capture(&stormy);
    assert!(report.weather.is_some());
    assert!(report.to_json().contains("\"weather\":"));
}

/// The preset's render overrides reach the frame's settings, blended in as the change arrives.
#[test]
fn a_presets_look_blends_in_over_its_transition() {
    use ackee_engine::render_volumes::blended_settings_at;
    use ackee_scene::weather::load_preset;

    let dir = scratch("profile");
    let mut world = world_with(
        &dir,
        r#"(environment: (exposure: 1.0, weather: Some(())), entities: [])"#,
    );
    let clear = blended_settings_at(&world, Some(Vec3::ZERO))
        .expect("settings")
        .settings
        .exposure;
    assert_eq!(clear, 1.0, "no preset, no override");

    let storm = load_preset(&dir, "storm").expect("the storm preset");
    let target = storm.profile.exposure.expect("the storm darkens the frame");
    world
        .resource_mut::<Weather>()
        .expect("weather")
        .apply_preset(&storm, 10.0);
    let arriving = blended_settings_at(&world, Some(Vec3::ZERO))
        .expect("settings")
        .settings
        .exposure;
    assert_eq!(arriving, clear, "nothing has happened yet");

    let mut schedule = schedule();
    for _ in 0..(10 * 60 + 1) {
        fixed_step(&mut schedule, &mut world);
    }
    let arrived = blended_settings_at(&world, Some(Vec3::ZERO))
        .expect("settings")
        .settings
        .exposure;
    assert!(
        (arrived - target).abs() < 1e-4,
        "the storm's exposure is in force: {arrived} against {target}"
    );
}

/// The weather's `fog_density` is added over the scene's fog, and it is the eased value that
/// is added: a fog sent in over ten seconds is half-way there at five, not switched at five.
#[test]
fn the_weathers_fog_eases_in_over_the_scenes() {
    use ackee_engine::render_volumes::blended_settings_at;

    let dir = scratch("fog");
    let scene = r#"(environment: (
        fog: (density: 0.01, height: 2.0, falloff: 0.2, albedo: (0.9, 0.9, 1.0), anisotropy: 0.4),
        weather: Some(()),
    ), entities: [])"#;
    let mut world = world_with(&dir, scene);
    let fog = |world: &World| {
        blended_settings_at(world, Some(Vec3::ZERO))
            .expect("settings")
            .settings
            .fog
    };
    let before = fog(&world);
    assert_eq!(
        before.density, 0.01,
        "no fog in the weather, the scene's own"
    );

    world
        .resource_mut::<Weather>()
        .expect("weather")
        .set_target(WeatherField::FogDensity, 0.06, 10.0);
    let mut schedule = schedule();
    for _ in 0..(5 * 60) {
        fixed_step(&mut schedule, &mut world);
    }
    let weather = world.resource::<Weather>().expect("weather").fog_density();
    assert!(
        weather > 0.0 && weather < 0.06,
        "half-way through the walk: {weather}"
    );
    let arriving = fog(&world);
    assert_eq!(
        arriving.density,
        0.01 + weather,
        "the scene's plus the eased value"
    );
    assert_eq!(
        (arriving.height, arriving.albedo),
        (before.height, before.albedo),
        "a density and nothing else"
    );

    for _ in 0..(5 * 60 + 1) {
        fixed_step(&mut schedule, &mut world);
    }
    assert!(
        (fog(&world).density - 0.07).abs() < 1e-6,
        "and all of it once it has arrived"
    );
}

/// A preset's look and its `fog_density` sum: the look's `fog` is the shape and the colour and
/// a little haze of its own, the field is the fog that eases in. The engine's `fog` preset is
/// split that way so its arrived total is the 0.085 it always drew.
#[test]
fn a_presets_fog_is_its_look_plus_its_field() {
    use ackee_engine::render_volumes::blended_settings_at;
    use ackee_scene::weather::load_preset;

    let dir = scratch("preset_fog");
    let mut world = world_with(&dir, r#"(environment: (weather: Some(())), entities: [])"#);
    let preset = load_preset(&dir, "fog").expect("the fog preset");
    let look = preset
        .profile
        .fog
        .expect("the fog preset has a look")
        .density;
    let field = preset.fog_density.expect("and a fog of its own");
    world
        .resource_mut::<Weather>()
        .expect("weather")
        .apply_preset(&preset, 0.0);
    let fog = blended_settings_at(&world, Some(Vec3::ZERO))
        .expect("settings")
        .settings
        .fog;
    assert_eq!(fog.density, look + field);
    assert!((fog.density - 0.085).abs() < 1e-6, "{}", fog.density);
}
