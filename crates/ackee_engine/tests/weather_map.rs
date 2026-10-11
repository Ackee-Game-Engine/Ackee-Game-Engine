//! Phase 53: the weather over the world, in a real headless run.
//!
//! A flat field under rain, with a cold volume over its east half, a storm cell drifting across
//! it and a climate. The surface grid gives each cell the field's weather, so the cold half
//! gathers snow while the rest is rained on; and `weather_at`, the map and the grid are the same
//! at one thread and at four. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::surface::SurfaceGrid;
use ackee_engine::weather_map::{WeatherMap, weather_at};
use ackee_engine::{App, Simulation};

const LEVEL: &str = r#"(
    environment: (
        seed: 9,
        weather: Some((
            time_of_day: 14.0,
            day_length: 120.0,
            advance_time: true,
            precipitation: (kind: Rain, intensity: 0.8),
            temperature: 6.0,
            wind: (direction: 90.0, speed: 8.0, gustiness: 0.4),
            climate: Some((diurnal_range: 4.0, lapse_rate: 6.5, humidity: 0.5)),
        )),
    ),
    entities: [
        (name: Some("Camera"), transform: (translation: (0.0, 3.0, 0.0)), camera: Some(())),
        (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (300.0, 0.5, 300.0))))),
        // The east of the field is below freezing, and what falls there falls as the
        // temperature says.
        (name: Some("Cold"), transform: (translation: (100.0, 0.0, 0.0)),
         weather_volume: Some((
             shape: Box(half_extents: (60.0, 50.0, 300.0)),
             falloff: 0.0,
             priority: 1,
             weather: (temperature: Some(-5.0), kind: Some(Auto)),
         ))),
        // A storm out west, carried east by the wind.
        (name: Some("Storm"), transform: (translation: (-150.0, 0.0, 60.0)),
         storm_cell: Some((radius: 60.0, precipitation: 1.0, lightning_rate: 0.0, wind: 4.0,
                           grow: 1.0, hold: 20.0, decay: 4.0, drift: 2.0, chill: 2.0))),
    ],
)"#;

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/weather_map")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn run(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().expect("the scene starts")
}

/// Phase 53: the cold half of the field gathers snow and stays dry, the rest is soaked and
/// bare, though the camera stands in the rain: each cell has the field's weather where it is.
#[test]
fn a_cold_region_gathers_snow_while_the_rest_is_rained_on() {
    let mut sim = run(&assets("regions"));
    for _ in 0..600 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let grid = world.resource::<SurfaceGrid>().expect("a surface grid");
    let (cold, warm) = ((100.0, -100.0), (-60.0, -100.0));
    let cold_weather = grid.cell_weather_at(cold.0, cold.1).expect("regional");
    let warm_weather = grid.cell_weather_at(warm.0, warm.1).expect("regional");
    assert!(
        cold_weather.snow > 0.5 && cold_weather.rain == 0.0,
        "{cold_weather:?}"
    );
    assert!(
        warm_weather.rain > 0.5 && warm_weather.snow == 0.0,
        "{warm_weather:?}"
    );
    assert!(grid.snow_depth_at(cold.0, cold.1) > 0.05);
    assert!(grid.wetness_at(cold.0, cold.1) < 0.05);
    assert_eq!(grid.snow_depth_at(warm.0, warm.1), 0.0);
    assert!(grid.wetness_at(warm.0, warm.1) > 0.9);
    // The camera is in the warm half: its own weather is rain.
    let weather = world.resource::<ackee_engine::weather::Weather>().unwrap();
    assert_eq!(
        weather.falling_kind(),
        ackee_engine::weather::PrecipitationKind::Rain
    );
}

/// Phase 53: lens drops are a camera effect a game can switch off at run time, whatever the
/// scene asks for.
#[test]
fn lens_drops_switch_off_at_run_time() {
    let dir = assets("lens_drops");
    let text = LEVEL.replace(
        "climate: Some((diurnal_range: 4.0, lapse_rate: 6.5, humidity: 0.5)),",
        "climate: Some((diurnal_range: 4.0, lapse_rate: 6.5, humidity: 0.5)),\n            sky_events: Some((lens_drops: true)),",
    );
    std::fs::write(dir.join("level.ron"), text).unwrap();
    let mut sim = run(&dir);
    let drops = |sim: &mut Simulation| {
        sim.step().unwrap();
        ackee_engine::weather_map::feed_sky_events(sim.world_mut());
        sim.world()
            .resource::<ackee_engine::render::sky_events::SkyEvents>()
            .map_or(0.0, |events| events.lens_drops)
    };
    assert!(drops(&mut sim) > 0.0, "out in the rain, drops land");
    ackee_engine::weather_map::set_lens_drops(sim.world_mut(), false);
    assert!(!ackee_engine::weather_map::lens_drops_enabled(sim.world()));
    assert_eq!(drops(&mut sim), 0.0, "switched off");
    ackee_engine::weather_map::set_lens_drops(sim.world_mut(), true);
    assert!(drops(&mut sim) > 0.0, "and on again");
}

/// Everything a run of the field says, every twentieth step: the weather at a grid of points,
/// the map's hash and the surface grid's.
fn field_run() -> String {
    let mut sim = run(&assets("threads"));
    let mut text = String::new();
    for step in 0..300 {
        sim.step().unwrap();
        if step % 20 != 0 {
            continue;
        }
        let world = sim.world();
        for i in -2..=2 {
            for j in -2..=2 {
                let point = Vec3::new(70.0 * i as f32, 15.0 * (i + 2) as f32, 70.0 * j as f32);
                let sample = weather_at(world, point).expect("weather");
                let bits: Vec<u32> = sample.values().iter().map(|v| v.to_bits()).collect();
                text += &format!("{step} {i} {j} {:?} {bits:?};", sample.kind);
            }
        }
        let map = world.resource::<WeatherMap>().unwrap().hash();
        let grid = world.resource::<SurfaceGrid>().unwrap().hash();
        text += &format!("\n{step} map {map:016x} grid {grid:016x}\n");
    }
    text
}

/// Phase 53a: `weather_at`, the map and the surface grid it drives are the same at one thread
/// and at four.
#[test]
fn weather_at_is_the_same_at_one_thread_and_many() {
    let first = field_run();
    if std::env::var_os("ACKEE_WEATHER_MAP_CHILD").is_some() {
        println!("FIELD {}", first.replace('\n', "|"));
        return;
    }
    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process.
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "weather_at_is_the_same_at_one_thread_and_many",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_WEATHER_MAP_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("FIELD "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("FIELD ").trim(),
            first.replace('\n', "|").trim(),
            "with ACKEE_THREADS={threads}"
        );
    }
}
