//! The ABI 1.15 weather calls in a game built the way a real one is.
//!
//! `ackee_script_host` cannot call the engine (the dependency runs the other way), so its
//! weather calls go through a `WeatherApi` the engine installs on the host. What the calls *do*
//! is covered in the host's own tests, and covered there in **both languages**: the scenario is
//! `crates/ackee_script_host/tests/common/weather.rs`, run from `probe_rust.Weatherman` by
//! `rust_modules.rs` and from `probe_cpp20.CppWeather` and `probe_cpp23.CppWeather` by
//! `cpp_modules.rs`, so the two probes are held to the same numbers about the same weather.
//! That is where the C++ side lives because that is where a C++ probe module is built with
//! CMake; the engine's own tests build Rust modules only, and the C++ SDK's side of the same
//! calls is checked against fakes in `sdk/cpp/tests/sdk_behavior.cpp`.
//!
//! What is covered *here* is what a game gets: a world built from [`GamePlugin`] alone, with no
//! renderer, as `ackee run --simulate` builds one — that the bridge is installed at all, that
//! the schedule raises the weather events the ABI polls, and that starting a client takes the
//! authority away from the setters. Nothing here needs a GPU.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::LoopbackHub;
use ackee_engine::netplay::{start_client, stop};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_engine::weather::{LightningStrike, Weather, WeatherField};

const WEATHERMAN: &str = "probe_rust.Weatherman";

/// A scene in drizzle at dusk with one scripted entity, and a sun for the clock to turn.
const LEVEL: &str = r#"(
    environment: (
        seed: 7,
        weather: Some((
            time_of_day: 18.5,
            day_length: 600.0,
            advance_time: false,
            latitude: 51.5,
            date: 172,
            cloud_cover: 0.4,
            temperature: 12.0,
        )),
    ),
    entities: [
        (name: Some("Sun"), directional_light: Some((sun: true))),
        (id: Some(1), name: Some("Forecaster"), components: [(type: "Weatherman", properties: {})]),
    ],
)"#;

/// A scratch asset directory with the engine's own presets in it, so `storm` is found by the
/// first rule the loader tries.
fn assets(test: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/weather-abi")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content/weather")).unwrap();
    for preset in ["clear", "storm", "blizzard"] {
        let file = format!("{preset}.weather.ron");
        std::fs::copy(
            repository.join("content/weather").join(&file),
            dir.join("content/weather").join(&file),
        )
        .unwrap();
    }
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.load_module(support::rust_module("probe_rust")).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn forecaster(game: &Simulation) -> Entity {
    game.world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, name)| name.0 == "Forecaster")
        .map(|(entity, _)| entity)
        .expect("the scene has a Forecaster")
}

fn call(game: &mut Simulation, function: &str, args: &[PropertyValue]) {
    let entity = forecaster(game);
    game.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(world, entity, "Weatherman", function, args)
        })
        .unwrap_or_else(|error| panic!("{function}: {error}"));
}

fn get(game: &Simulation, field: &str) -> PropertyValue {
    let world = game.world();
    let entity = forecaster(game);
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, WEATHERMAN, field)
        .unwrap_or_else(|| panic!("{field} missing"))
}

fn float(game: &Simulation, field: &str) -> f32 {
    match get(game, field) {
        PropertyValue::F32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn count(game: &Simulation, field: &str) -> i32 {
    match get(game, field) {
        PropertyValue::I32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn flag(game: &Simulation, field: &str) -> bool {
    matches!(get(game, field), PropertyValue::Bool(true))
}

/// A game built from the plugin alone has the bridge: without one installed every call answers
/// as it does in a scene with no weather, which is what this would catch.
#[test]
fn a_game_built_from_the_plugin_reaches_the_weather() {
    let mut game = game(&assets("bridge"));
    game.step().unwrap();

    call(&mut game, "read", &[]);
    assert_eq!(float(&game, "cloud"), 0.4);
    assert_eq!(float(&game, "temperature"), 12.0);
    assert_eq!(float(&game, "hours"), 18.5);
    assert_eq!(count(&game, "date"), 172);
    assert!(
        float(&game, "sun_y") > 0.0,
        "half past six on the longest day is daylight at 51.5 north"
    );
    let sun = Vec3::new(
        float(&game, "sun_x"),
        float(&game, "sun_y"),
        float(&game, "sun_z"),
    );
    let engine = game.world().resource::<Weather>().unwrap().sun_direction();
    assert!((sun - engine).length() < 1e-5, "{sun} vs {engine}");

    // Setting reaches the resource the renderer and the systems read.
    call(&mut game, "brew", &[PropertyValue::F32(60.0)]);
    assert!(flag(&game, "set_ok"));
    let weather = game.world().resource::<Weather>().unwrap();
    assert_eq!(weather.target(WeatherField::WindSpeed), 18.0);
    assert_eq!(weather.target(WeatherField::LightningRate), 240.0);

    call(
        &mut game,
        "settle",
        &[
            PropertyValue::String("storm".to_owned()),
            PropertyValue::F32(2.25),
        ],
    );
    assert!(flag(&game, "preset_ok") && flag(&game, "clock_ok"));
    let weather = game.world().resource::<Weather>().unwrap();
    assert_eq!(weather.preset_name(), Some("storm"));
    assert_eq!(weather.time_of_day, 2.25);
}

/// The schedule raises the events the ABI polls: the `weather events` system runs after
/// `weather` on the fixed step, so a component polling on the next frame sees them.
#[test]
fn the_schedule_raises_the_events_gameplay_polls() {
    let mut game = game(&assets("events"));
    game.step().unwrap();
    call(&mut game, "watch_sky", &[]);
    let quiet = (count(&game, "changes"), count(&game, "strikes"));

    // A bolt handed over the way the network hands a client one, and a change of target.
    {
        let weather = game.world_mut().resource_mut::<Weather>().unwrap();
        weather.set_authority(false);
        weather.receive_strike(LightningStrike {
            tick: 3,
            position: Vec3::new(300.0, 0.0, -400.0),
            seed: 0x5eed,
        });
        weather.set_target(WeatherField::FogDensity, 0.2, 5.0);
    }
    game.step().unwrap();
    call(&mut game, "watch_sky", &[]);
    assert_eq!(count(&game, "strikes"), quiet.1 + 1, "the bolt was raised");
    assert_eq!(
        count(&game, "changes"),
        quiet.0 + 1,
        "and the change of target, once rather than every tick"
    );
    assert_eq!(
        count(&game, "strike_tick"),
        3,
        "the tick the weather decided on it, not the one it fired on"
    );
    assert!(
        float(&game, "nearest_strike") > 0.0,
        "and how far away it was"
    );

    // Nothing new happened, so the next step raises nothing.
    game.step().unwrap();
    call(&mut game, "watch_sky", &[]);
    assert_eq!(count(&game, "strikes"), quiet.1 + 1, "no bolt twice");
    assert_eq!(count(&game, "changes"), quiet.0 + 1, "no change twice");
}

/// Joining a server takes the authority away from the setters, and leaving gives it back.
#[test]
fn a_client_may_read_the_weather_but_not_set_it() {
    let mut game = game(&assets("authority"));
    game.step().unwrap();
    let hub = LoopbackHub::with_seed(3);
    start_client(game.world_mut(), hub.client()).unwrap();
    assert!(!game.world().resource::<Weather>().unwrap().has_authority());

    call(&mut game, "brew", &[PropertyValue::F32(1.0)]);
    assert!(!flag(&game, "set_ok"), "a client is told no");
    call(
        &mut game,
        "settle",
        &[
            PropertyValue::String("storm".to_owned()),
            PropertyValue::F32(9.0),
        ],
    );
    assert!(!flag(&game, "preset_ok") && !flag(&game, "clock_ok"));
    let weather = game.world().resource::<Weather>().unwrap();
    assert_eq!(weather.preset_name(), None, "nothing was applied");
    assert_eq!(weather.time_of_day, 18.5, "and the clock did not move");

    // Reading is the same on every machine.
    call(&mut game, "read", &[]);
    assert_eq!(float(&game, "hours"), 18.5);
    assert_eq!(float(&game, "cloud"), 0.4);

    stop(game.world_mut());
    assert!(game.world().resource::<Weather>().unwrap().has_authority());
    call(&mut game, "brew", &[PropertyValue::F32(1.0)]);
    assert!(flag(&game, "set_ok"), "standalone play decides again");
}

/// Loops started from gameplay reach the audio queue and the report, the way one-shots do.
#[test]
fn a_loop_started_from_gameplay_is_played_and_recorded() {
    let mut game = game(&assets("loops"));
    game.step().unwrap();
    call(&mut game, "listen", &[]);
    assert!(flag(&game, "loop_started"), "a handle came back at once");
    let handle = count(&game, "loop_handle");
    assert!(handle > 0);
    // The requests are applied at the end of the frame, in the order they were asked for.
    game.step().unwrap();
    let report = ackee_engine::game::GameReport::capture(game.world());
    assert_eq!(
        report.sounds,
        [
            format!("loop {handle} start sfx wind.wav 0.4"),
            format!("loop {handle} volume 0.9"),
            format!("loop {handle} stop 1.5"),
        ],
        "the loop, its volume and its stop are all in the report"
    );
}
